use super::*;

pub(super) fn background_scheduler_loop(
    rx: std::sync::mpsc::Receiver<BackgroundSchedulerCommand>,
    req_tx: tokio::sync::mpsc::UnboundedSender<WorkerReq>,
    video_background_req_tx: tokio::sync::mpsc::UnboundedSender<VideoReq>,
    generation: Arc<AtomicU64>,
    lanes: Arc<ThumbnailLaneState>,
    artifact_ids: BackgroundSchedulerArtifactIds,
    background_scheduler_ready: Arc<std::sync::atomic::AtomicBool>,
) {
    let BackgroundSchedulerArtifactIds {
        visible: visible_artifact_ids,
        prefetch: prefetch_artifact_ids,
    } = artifact_ids;
    let mut jobs = BackgroundSchedulerJobs::default();
    let mut job_generation = generation.load(Ordering::Relaxed);
    let mut plan_revision = 0;
    let mut credit = 0.0;
    let mut last_refill_at = Instant::now();

    loop {
        if !background_scheduler_ready.load(Ordering::Acquire) {
            match rx.recv() {
                Ok(BackgroundSchedulerCommand::Replace {
                    jobs: replacement,
                    generation: replacement_generation,
                    plan_revision: replacement_plan_revision,
                }) => {
                    jobs.replace(replacement);
                    job_generation = replacement_generation;
                    plan_revision = replacement_plan_revision;
                    credit = 0.0;
                    last_refill_at = Instant::now();
                }
                Ok(BackgroundSchedulerCommand::Append {
                    jobs: additions,
                    plan_revision: addition_plan_revision,
                }) => {
                    if addition_plan_revision == plan_revision {
                        jobs.append(additions);
                    }
                }
                Ok(BackgroundSchedulerCommand::Update {
                    id,
                    job,
                    plan_revision: update_plan_revision,
                }) => {
                    if update_plan_revision == plan_revision {
                        jobs.update(id, job);
                    }
                }
                Ok(BackgroundSchedulerCommand::SetVisible(ids)) => {
                    if let Ok(mut visible) = visible_artifact_ids.lock() {
                        *visible = ids;
                    }
                    background_scheduler_ready.store(true, Ordering::Release);
                }
                Ok(BackgroundSchedulerCommand::SetPrefetch(ids)) => {
                    if let Ok(mut prefetch) = prefetch_artifact_ids.lock() {
                        *prefetch = ids;
                    }
                }
                Ok(BackgroundSchedulerCommand::Clear) => {
                    jobs.clear();
                    credit = 0.0;
                    last_refill_at = Instant::now();
                    job_generation = generation.load(Ordering::Relaxed);
                }
                Ok(BackgroundSchedulerCommand::Shutdown) | Err(_) => return,
            }
            continue;
        }

        if jobs.is_empty() {
            match rx.recv() {
                Ok(BackgroundSchedulerCommand::Replace {
                    jobs: replacement,
                    generation: replacement_generation,
                    plan_revision: replacement_plan_revision,
                }) => {
                    jobs.replace(replacement);
                    job_generation = replacement_generation;
                    plan_revision = replacement_plan_revision;
                    credit = 0.0;
                    last_refill_at = Instant::now();
                }
                Ok(BackgroundSchedulerCommand::Append {
                    jobs: additions,
                    plan_revision: addition_plan_revision,
                }) => {
                    if addition_plan_revision == plan_revision {
                        jobs.append(additions);
                    }
                }
                Ok(BackgroundSchedulerCommand::Update {
                    id,
                    job,
                    plan_revision: update_plan_revision,
                }) => {
                    if update_plan_revision == plan_revision {
                        jobs.update(id, job);
                    }
                }
                Ok(BackgroundSchedulerCommand::SetVisible(ids)) => {
                    if let Ok(mut visible) = visible_artifact_ids.lock() {
                        *visible = ids;
                    }
                }
                Ok(BackgroundSchedulerCommand::SetPrefetch(ids)) => {
                    if let Ok(mut prefetch) = prefetch_artifact_ids.lock() {
                        *prefetch = ids;
                    }
                }
                Ok(BackgroundSchedulerCommand::Clear) => {
                    jobs.clear();
                    credit = 0.0;
                    last_refill_at = Instant::now();
                    job_generation = generation.load(Ordering::Relaxed);
                    background_scheduler_ready.store(false, Ordering::Release);
                }
                Ok(BackgroundSchedulerCommand::Shutdown) | Err(_) => return,
            }
            continue;
        }

        if generation.load(Ordering::Relaxed) != job_generation {
            jobs.clear_for_generation_change();
            credit = 0.0;
            last_refill_at = Instant::now();
            job_generation = generation.load(Ordering::Relaxed);
            continue;
        }

        let now = Instant::now();
        let elapsed = now.saturating_duration_since(last_refill_at).as_secs_f64();
        credit = (credit + elapsed * (BACKGROUND_ARTIFACT_CHECKS_PER_MINUTE as f64 / 60.0))
            .min(BACKGROUND_ARTIFACT_MAX_CREDIT);
        last_refill_at = now;
        let budget = credit.floor() as usize;
        if budget == 0 {
            let rate_per_second = BACKGROUND_ARTIFACT_CHECKS_PER_MINUTE as f64 / 60.0;
            let until_credit = ((1.0 - credit).max(0.0) / rate_per_second).max(0.001);
            match rx.recv_timeout(Duration::from_secs_f64(until_credit)) {
                Ok(command) => match command {
                    BackgroundSchedulerCommand::Replace {
                        jobs: replacement,
                        generation: replacement_generation,
                        plan_revision: replacement_plan_revision,
                    } => {
                        jobs.replace(replacement);
                        job_generation = replacement_generation;
                        plan_revision = replacement_plan_revision;
                        credit = 0.0;
                        last_refill_at = Instant::now();
                    }
                    BackgroundSchedulerCommand::Append {
                        jobs: additions,
                        plan_revision: addition_plan_revision,
                    } => {
                        if addition_plan_revision == plan_revision {
                            jobs.append(additions);
                        }
                    }
                    BackgroundSchedulerCommand::Update {
                        id,
                        job,
                        plan_revision: update_plan_revision,
                    } => {
                        if update_plan_revision == plan_revision {
                            jobs.update(id, job);
                        }
                    }
                    BackgroundSchedulerCommand::SetVisible(ids) => {
                        if let Ok(mut visible) = visible_artifact_ids.lock() {
                            *visible = ids;
                        }
                    }
                    BackgroundSchedulerCommand::SetPrefetch(ids) => {
                        if let Ok(mut prefetch) = prefetch_artifact_ids.lock() {
                            *prefetch = ids;
                        }
                    }
                    BackgroundSchedulerCommand::Clear => {
                        jobs.clear();
                        credit = 0.0;
                        last_refill_at = Instant::now();
                        job_generation = generation.load(Ordering::Relaxed);
                        background_scheduler_ready.store(false, Ordering::Release);
                    }
                    BackgroundSchedulerCommand::Shutdown => return,
                },
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
            continue;
        }

        for _ in 0..budget {
            let Some(job) = jobs.pop_next() else {
                break;
            };
            credit -= 1.0;
            let id = match &job {
                BackgroundArtifactJob::Image { task, .. } => &task.book_id,
                BackgroundArtifactJob::Video(task) => &task.book_id,
            };
            if background_artifact_is_visible(&visible_artifact_ids, id)
                || background_artifact_is_visible(&prefetch_artifact_ids, id)
            {
                continue;
            }
            match job {
                BackgroundArtifactJob::Image {
                    task,
                    page_map_only,
                } => {
                    if page_map_only {
                        let _ = req_tx.send(WorkerReq::PageMapOnly(task, job_generation));
                    } else {
                        lanes.mark_request_pending(ThumbnailLane::Image, RequestOrigin::Background);
                        if req_tx
                            .send(WorkerReq::Task(
                                task,
                                job_generation,
                                RequestOrigin::Background,
                            ))
                            .is_err()
                        {
                            lanes.retire_request_pending(
                                ThumbnailLane::Image,
                                RequestOrigin::Background,
                            );
                        }
                    }
                }
                BackgroundArtifactJob::Video(task) => {
                    lanes.mark_request_pending(ThumbnailLane::Video, RequestOrigin::Background);
                    if video_background_req_tx
                        .send(VideoReq::Task(
                            task,
                            job_generation,
                            RequestOrigin::Background,
                        ))
                        .is_err()
                    {
                        lanes.retire_request_pending(
                            ThumbnailLane::Video,
                            RequestOrigin::Background,
                        );
                    }
                }
            }
        }
    }
}
