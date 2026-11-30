//! Library window handling for thumbnail, preview, and page-map worker results.
use super::*;
struct DisplayResultAckGuard {
    worker: Arc<ThumbWorker>,
    request_key: ThumbTaskKey,
}

impl Drop for DisplayResultAckGuard {
    fn drop(&mut self) {
        self.worker.acknowledge_display_result(&self.request_key);
    }
}

impl LibraryWindow {
    fn take_bgra_pixels_for_upload(
        pixels: Arc<crate::domain::bgra8::Bgra8Pixels>,
    ) -> crate::domain::bgra8::Bgra8Pixels {
        Arc::try_unwrap(pixels).unwrap_or_else(|shared| shared.as_ref().clone())
    }

    fn is_current_display_request(&self, request_key: &ThumbTaskKey) -> bool {
        self.thumbnail_store.is_current_display_request(request_key)
    }

    fn clear_video_thumbnail_request(
        &mut self,
        book_id: &BookId,
        request: VideoThumbnailRequest,
    ) -> bool {
        if self.thumbnail_store.video_request(book_id) != Some(request) {
            return false;
        }
        self.thumbnail_store.clear_video_request(book_id);
        self.thumbnail_store.clear_loading(book_id);
        true
    }

    fn apply_page_map_status(&mut self, status: PageMapStatus, cx: &mut Context<Self>) -> bool {
        if status.task_generation != self.thumb_worker.current_generation()
            || status.task_artifact_generation != self.thumb_worker.current_artifact_generation()
            || !self
                .thumb_worker
                .is_book_artifact_current(&status.book_id, status.task_book_artifact_generation)
        {
            return false;
        }
        let current_revision = self
            .model
            .source_snapshots
            .get(&status.book_id)
            .map(|snapshot| SourceRevision::from_file_state(snapshot.size, snapshot.modified));
        if current_revision.as_ref() != Some(&status.source_revision) {
            return false;
        }
        let entry = self.model.entry_for_selection(&status.book_id).cloned();
        let previous_page_count = entry
            .as_ref()
            .and_then(|entry| self.model.static_page_count(entry));
        self.model.apply_page_map_status(
            status.book_id.clone(),
            status.source_revision.clone(),
            status.failed,
            status.page_count,
        );
        let page_map_failure = (status.source_revision.clone(), status.failed);
        let failure_changed =
            self.page_map_failure_cache.get(&status.book_id) != Some(&page_map_failure);
        if failure_changed {
            self.page_map_failure_cache
                .insert(status.book_id.clone(), page_map_failure);
            self.page_map_failure_revision = self.page_map_failure_revision.wrapping_add(1);
        }
        let current_page_count = entry
            .as_ref()
            .and_then(|entry| self.model.static_page_count(entry));
        let count_changed = previous_page_count != current_page_count;
        if count_changed
            && self.preview.target.as_ref() == Some(&status.book_id)
            && self.preview.hovered.as_ref() == Some(&status.book_id)
            && let Some(entry) = entry
        {
            self.start_preview(entry, cx);
        }
        count_changed || failure_changed
    }

    pub(super) fn listen_thumbnails(
        &mut self,
        rx: mpsc::Receiver<()>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |weak: WeakEntity<Self>, cx| {
            let mut receiver = rx;
            let mut resume_after_idle = false;
            loop {
                if !resume_after_idle {
                    let task = cx.background_spawn(async move {
                        let signal = receiver.recv();
                        (receiver, signal)
                    });
                    let (returned, status) = task.await;
                    receiver = returned;
                    if status.is_err() {
                        break;
                    }
                }
                resume_after_idle = false;
                // Worker results share this channel only as wake hints. Collapse
                // queued hints so one result burst does not schedule empty UI drains.
                receiver.try_iter().for_each(drop);
                let needs_continuation =
                    match weak.update(cx, |this, cx| this.collect_thumbnails(cx)) {
                        Ok(result) => result,
                        Err(_) => break,
                    };
                if needs_continuation {
                    // Let queued input run before materializing the next bounded batch.
                    // This continuation depends on the foreground executor, not a frame
                    // callback that can be dropped independently of the worker results.
                    cx.foreground_executor()
                        .spawn_when_idle(Some(Duration::from_millis(16)), async {})
                        .await;
                    resume_after_idle = true;
                }
            }
        })
        .detach();
    }
}

#[path = "thumbnail_collect.rs"]
mod thumbnail_collect;
#[path = "thumbnail_collect_handlers.rs"]
mod thumbnail_collect_handlers;
