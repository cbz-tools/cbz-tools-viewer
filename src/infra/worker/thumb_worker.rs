//! サムネイル生成と Page Map 反映をまとめる worker。
//!
//! UI には先にサムネイルを返し、永続化と Page Map 反映は後段で処理する。
//! complete / slow Page Map の実処理は `PageMapCoordinator` に委譲する。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use parking_lot::RwLock;
use tokio::sync::{Notify, Semaphore, oneshot};

use super::storage_medium::StorageMedium;
use crate::domain::archive::BookId;
use crate::domain::archive_settings::CoverSetting;
use crate::domain::bgra8::Bgra8Pixels;
use crate::domain::page::ImageFormatHint;
use crate::domain::page_map::{BookPageMap, SourceRevision};
use crate::domain::thumbnail::Thumbnail;
#[cfg(feature = "rar")]
use crate::infra::archive::page_map::{
    RarPageMapFastStatus, build_book_page_map_fast_from_rar_path,
};
use crate::infra::archive::sevenz::{
    SevenZPageMapFastStatus, build_book_page_map_fast_from_sevenz_path,
};
use crate::infra::archive::{
    BookReader, BookSourceKind, book_source_kind,
    epub::{EpubImageReader, EpubPageMapFastOutcome, build_book_page_map_fast_from_epub_reader},
    folder::FolderImageReader,
    open_book_reader,
    page_map::{
        FolderPageMapFastLaneOutput, FolderPageMapFastStatus, ZipPageMapFastOutput,
        ZipPageMapFastStatus, ZipPageMapIssueReason, build_folder_page_map_fast_lanes,
        build_zip_page_map_fast_lanes,
    },
};
use crate::infra::cache::artifact_failure::{ArtifactFailureDiskCache, ArtifactKind};
use crate::infra::cache::disk::DiskCache;
use crate::infra::cache::memory::ThumbMemCache;
use crate::infra::cache::page_map::PageMapDiskCache;
use crate::infra::image::decode as img;
use crate::infra::page_map::coordinator::{
    BookArtifactGenerations, PageMapCompleteRequest, PageMapCoordinator, PageMapFastPersistRequest,
    PageMapReadyPersistRequest, PageMapStatus, current_book_artifact_generation,
    invalidate_book_artifact_generation,
};
use crate::infra::page_map::viewer_bootstrap::try_load_existing_viewer_page_map_for_spad;
use crate::infra::video_frame::{VideoFrameError, VideoFrameSource};
use crate::repaint::RepaintNotifier;
use crate::util::archive_path::is_supported_image_path;

/// 通常スロットのタイムアウト。PNG デコード等の長時間処理を許容するため 15s に延ばす。
const NORMAL_TIMEOUT: Duration = Duration::from_secs(15);
/// OOM と長時間ブロックを避けるための thumb 用 raw データ上限。
const MAX_THUMB_RAW_BYTES: usize = 256 * 1024 * 1024;
/// Library thumbnail cache budget を CPU 側 ThumbMemCache にも適用する。
const THUMB_MEM_CACHE_MAX_BYTES: usize = 256 * 1024 * 1024;
/// 動画代表フレームを取得する位置の割合。
const VIDEO_THUMB_POSITION_RATIO: f64 = 0.05;
const ANIMATED_PREVIEW_SCRUB_BUCKET_SLOTS: usize = 16;
const ANIMATED_PREVIEW_SCRUB_FRAMES_PER_TURN: usize = 8;
pub(crate) const BACKGROUND_ARTIFACT_CHECKS_PER_MINUTE: usize = 3_000;
const BACKGROUND_ARTIFACT_MAX_CREDIT: f64 = 8.0;

// ── 公開型 ────────────────────────────────────────────────────────────────────

/// UI → Worker へのリクエスト
#[derive(Clone)]
pub struct ThumbTask {
    pub book_id: BookId,
    pub path: Arc<Path>,
    /// Library 側で解決済みの本単位表紙設定。worker は設定ファイルを読まない。
    pub cover_setting: CoverSetting,
    pub target_width: u16,
    /// 要求時点のファイルサイズ。処理完了までに変化した古い結果を UI に返さないために使う。
    pub expected_size: u64,
    /// 要求時点の更新日時。処理完了までに変化した古い結果を UI に返さないために使う。
    pub expected_modified: Option<SystemTime>,
    /// 同一 path/id のファイル内容が変わった場合、古い memory/disk thumb cache を使わず再生成する。
    pub bypass_cache: bool,
    pub(crate) book_artifact_generation: u64,
    pub(crate) thumbnail_generation: u64,
}

/// UI → Worker への動画サムネイル要求。normal task/cache とは別経路で扱う。
#[derive(Clone)]
pub struct VideoThumbTask {
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub target_width: u16,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub(crate) book_artifact_generation: u64,
}

/// Runtime-only video preview request. It never enters the thumbnail lanes or caches.
#[derive(Clone)]
pub struct VideoPreviewTask {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub target_width: u16,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub scene_percent: u8,
}

/// Runtime-only animated image preview request. It never enters the thumbnail
/// lanes or caches and is served by the existing preview worker thread.
#[derive(Clone)]
pub struct AnimatedPreviewTask {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub target_width: u16,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    /// `None` keeps the existing native-timing AUTO loop. `Some` selects a
    /// quantized time-scrub target.
    pub scrub_bucket: Option<u16>,
    pub scrub_bucket_count: u16,
    /// Bounded metadata carried by the replaceable command. These buckets were
    /// superseded while a decode could already be active and must not remain
    /// protected by the worker's last-success guard.
    pub abandon_bucket_mask: u64,
}

/// Runtime-only static page preview request. It never enters thumbnail lanes,
/// Page Map generation, or any cache.
#[derive(Clone)]
pub struct StaticPreviewTask {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub target_width: u16,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub page_index: u32,
    pub page_count: usize,
}

/// Worker → UI への成功レスポンス
pub struct ReadyThumb {
    pub book_id: BookId,
    pub book_artifact_generation: u64,
    pub thumbnail_generation: u64,
    pub pixels: Arc<Bgra8Pixels>,
    pub width: u16,
    pub height: u16,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    /// True only when this request decoded/resized the source instead of using a cache.
    pub generated: bool,
}

/// Video success response carries the source revision validated by the worker.
pub struct VideoReady {
    pub ready: ReadyThumb,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub generation: u64,
}

pub struct VideoPreviewReady {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub scene_percent: u8,
    pub pixels: Arc<Bgra8Pixels>,
    pub width: u16,
    pub height: u16,
}

pub struct VideoPreviewFailed {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub scene_percent: u8,
    /// True when this result ends the decoder session; later VideoScene commands cannot be served.
    pub session_ended: bool,
}

pub struct AnimatedPreviewReady {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub frame_index: u64,
    pub delay_ms: u32,
    pub scrub_bucket: Option<u16>,
    pub abandon_ack_bucket_mask: u64,
    pub pixels: Arc<Bgra8Pixels>,
    pub width: u16,
    pub height: u16,
}

pub struct AnimatedPreviewFailed {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub frame_index: u64,
    pub scrub_bucket: Option<u16>,
    pub abandon_ack: bool,
    pub abandon_ack_bucket_mask: u64,
}

pub struct AnimatedPreviewUnavailable {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub scrub_bucket: Option<u16>,
    pub abandon_ack_bucket_mask: u64,
}

pub struct StaticPreviewReady {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub page_index: u32,
    pub pixels: Arc<Bgra8Pixels>,
    pub width: u16,
    pub height: u16,
}

pub struct StaticPreviewFailed {
    pub session_id: u64,
    pub book_id: BookId,
    pub path: Arc<Path>,
    pub expected_size: u64,
    pub expected_modified: Option<SystemTime>,
    pub page_index: u32,
}

/// Worker → UI へのメッセージ
pub enum WorkerMsg {
    Ready(ReadyThumb),
    ReadyWithGeneration {
        ready: ReadyThumb,
        task_generation: u64,
        request_key: ThumbTaskKey,
    },
    ThumbnailGenerated {
        book_id: BookId,
        task_generation: u64,
        book_artifact_generation: u64,
        thumbnail_generation: u64,
        expected_size: u64,
        expected_modified: Option<SystemTime>,
        request_key: ThumbTaskKey,
    },
    VideoReady(VideoReady),
    VideoPreviewReady(VideoPreviewReady),
    VideoPreviewFailed(VideoPreviewFailed),
    VideoPreviewStale(VideoPreviewFailed),
    AnimatedPreviewReady(AnimatedPreviewReady),
    AnimatedPreviewFailed(AnimatedPreviewFailed),
    AnimatedPreviewStale(AnimatedPreviewFailed),
    AnimatedPreviewUnavailable(AnimatedPreviewUnavailable),
    StaticPreviewReady(StaticPreviewReady),
    StaticPreviewFailed(StaticPreviewFailed),
    StaticPreviewStale(StaticPreviewFailed),
    Failed(BookId),
    FailedWithRevision {
        book_id: BookId,
        task_generation: u64,
        expected_size: u64,
        expected_modified: Option<SystemTime>,
        book_artifact_generation: u64,
        thumbnail_generation: u64,
        request_key: Option<ThumbTaskKey>,
    },
    /// サムネイル生成の恒久失敗。UI へ FailedPermanent として返す。
    /// rar / avif feature 無効時や、内容として確定的に失敗しているケースを含む。
    FailedPermanent(BookId),
    FailedPermanentWithRevision {
        book_id: BookId,
        task_generation: u64,
        expected_size: u64,
        expected_modified: Option<SystemTime>,
        book_artifact_generation: u64,
        thumbnail_generation: u64,
        request_key: Option<ThumbTaskKey>,
    },
    /// 要求後に同じ path/id のファイル内容が変わった古いタスク。UI へ失敗状態としては反映しない。
    Stale(BookId),
    /// 表示用サムネイルの古いタスク。UI 側で該当する表示要求だけを再試行可能にする。
    DisplayStale {
        book_id: BookId,
        path: Arc<Path>,
        cover_setting: CoverSetting,
        expected_size: u64,
        expected_modified: Option<SystemTime>,
        target_width: u16,
        bypass_cache: bool,
        task_generation: u64,
        book_artifact_generation: u64,
        thumbnail_generation: u64,
        source_revision_matches: bool,
    },
    /// VideoFile の古いタスク。要求時点の source snapshot を UI 側で照合して
    /// 新しい video request の Loading 状態を誤って解除しないために使う。
    VideoStale {
        book_id: BookId,
        expected_size: u64,
        expected_modified: Option<SystemTime>,
        generation: u64,
    },
    PageMapStatus(PageMapStatus),
}

impl WorkerMsg {
    pub(crate) fn counts_toward_thumb_result_budget(&self) -> bool {
        matches!(
            self,
            Self::Ready(_)
                | Self::ReadyWithGeneration { .. }
                | Self::ThumbnailGenerated { .. }
                | Self::VideoReady(_)
                | Self::VideoStale { .. }
                | Self::Failed(_)
                | Self::FailedWithRevision { .. }
                | Self::FailedPermanent(_)
                | Self::FailedPermanentWithRevision { .. }
                | Self::Stale(_)
                | Self::DisplayStale { .. }
        )
    }

    pub(crate) fn display_request_key(&self) -> Option<ThumbTaskKey> {
        match self {
            Self::ReadyWithGeneration { request_key, .. }
            | Self::ThumbnailGenerated { request_key, .. } => Some(request_key.clone()),
            Self::FailedWithRevision {
                request_key: Some(request_key),
                ..
            }
            | Self::FailedPermanentWithRevision {
                request_key: Some(request_key),
                ..
            } => Some(request_key.clone()),
            Self::FailedWithRevision {
                request_key: None, ..
            }
            | Self::FailedPermanentWithRevision {
                request_key: None, ..
            } => None,
            Self::DisplayStale {
                book_id,
                path,
                cover_setting,
                target_width,
                expected_size,
                expected_modified,
                bypass_cache,
                task_generation,
                book_artifact_generation,
                thumbnail_generation,
                ..
            } => Some(ThumbTaskKey {
                book_id: book_id.clone(),
                path: Arc::clone(path),
                cover_setting: *cover_setting,
                target_width: *target_width,
                expected_size: *expected_size,
                expected_modified: *expected_modified,
                bypass_cache: *bypass_cache,
                task_generation: *task_generation,
                book_artifact_generation: *book_artifact_generation,
                thumbnail_generation: *thumbnail_generation,
            }),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct ThumbResultSender {
    inner: std::sync::mpsc::Sender<WorkerMsg>,
    display_result_pending: Arc<Mutex<HashSet<ThumbTaskKey>>>,
}

impl ThumbResultSender {
    fn send(&self, message: WorkerMsg) -> bool {
        let request_key = message.display_request_key();
        if let Some(key) = request_key.as_ref() {
            self.display_result_pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(key.clone());
        }
        let success = self.inner.send(message).is_ok();
        if !success && let Some(key) = request_key {
            self.display_result_pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&key);
        }
        success
    }
}

#[derive(Clone)]
pub(crate) enum BackgroundArtifactJob {
    Image {
        task: ThumbTask,
        page_map_only: bool,
    },
    Video(VideoThumbTask),
}

fn background_artifact_job_book_id(job: &BackgroundArtifactJob) -> &BookId {
    match job {
        BackgroundArtifactJob::Image { task, .. } => &task.book_id,
        BackgroundArtifactJob::Video(task) => &task.book_id,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestOrigin {
    Visible,
    Background,
}

impl RequestOrigin {
    fn is_visible(self) -> bool {
        matches!(self, Self::Visible)
    }
}

type ThumbnailGenerations = Arc<Mutex<HashMap<BookId, u64>>>;

fn current_thumbnail_generation(generations: &ThumbnailGenerations, id: &BookId) -> u64 {
    let locked = generations.lock();
    locked
        .ok()
        .and_then(|values| values.get(id).copied())
        .unwrap_or(0)
}

fn invalidate_thumbnail_generation(generations: &ThumbnailGenerations, id: &BookId) {
    if let Ok(mut values) = generations.lock() {
        let generation = values.entry(id.clone()).or_insert(0);
        *generation = generation.saturating_add(1);
    }
}

// ── ThumbWorker ───────────────────────────────────────────────────────────────

pub struct ThumbWorker {
    req_tx: tokio::sync::mpsc::UnboundedSender<WorkerReq>,
    video_req_tx: tokio::sync::mpsc::UnboundedSender<VideoReq>,
    video_background_req_tx: tokio::sync::mpsc::UnboundedSender<VideoReq>,
    resp_rx: std::sync::Mutex<std::sync::mpsc::Receiver<WorkerMsg>>,
    generation: Arc<AtomicU64>,
    artifact_generation: Arc<AtomicU64>,
    book_artifact_generations: BookArtifactGenerations,
    thumbnail_generations: ThumbnailGenerations,
    artifact_failure_cache: Option<Arc<ArtifactFailureDiskCache>>,
    artifact_gate: Arc<RwLock<()>>,
    mem_cache: Arc<ThumbMemCache>,
    in_flight: Arc<Mutex<HashSet<(ThumbTaskKey, u64)>>>,
    display_result_pending: Arc<Mutex<HashSet<ThumbTaskKey>>>,
    lanes: Arc<ThumbnailLaneState>,
    display_mailbox: Arc<DisplayThumbMailbox>,
    preview_control: Arc<PreviewControl>,
    animated_result: Arc<Mutex<Option<WorkerMsg>>>,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
    prefetch_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
    background_scheduler_ready: Arc<std::sync::atomic::AtomicBool>,
    background_scheduler_tx: std::sync::mpsc::Sender<BackgroundSchedulerCommand>,
    background_scheduler_handle: Mutex<Option<thread::JoinHandle<()>>>,
}

enum BackgroundSchedulerCommand {
    Replace {
        jobs: Vec<BackgroundArtifactJob>,
        generation: u64,
        plan_revision: u64,
    },
    Append {
        jobs: Vec<BackgroundArtifactJob>,
        plan_revision: u64,
    },
    Update {
        id: BookId,
        job: Option<BackgroundArtifactJob>,
        plan_revision: u64,
    },
    SetVisible(HashSet<BookId>),
    SetPrefetch(HashSet<BookId>),
    Clear,
    Shutdown,
}

#[derive(Default)]
struct BackgroundSchedulerJobs {
    queued: VecDeque<(BookId, u64)>,
    jobs: HashMap<BookId, (u64, BackgroundArtifactJob)>,
    scheduled_ids: HashSet<BookId>,
    suppressed_ids: HashSet<BookId>,
    next_ticket: u64,
}

impl BackgroundSchedulerJobs {
    fn next_ticket(&mut self) -> u64 {
        self.next_ticket = self.next_ticket.wrapping_add(1);
        self.next_ticket
    }

    fn clear(&mut self) {
        self.queued.clear();
        self.jobs.clear();
        self.scheduled_ids.clear();
        self.suppressed_ids.clear();
    }

    fn clear_for_generation_change(&mut self) {
        self.queued.clear();
        self.jobs.clear();
        self.scheduled_ids.clear();
    }

    fn replace(&mut self, replacements: Vec<BackgroundArtifactJob>) {
        self.clear();
        self.append(replacements);
    }

    fn append(&mut self, additions: Vec<BackgroundArtifactJob>) {
        for job in additions {
            let id = background_artifact_job_book_id(&job).clone();
            if self.suppressed_ids.contains(&id) || !self.scheduled_ids.insert(id.clone()) {
                continue;
            }
            let ticket = self.next_ticket();
            self.jobs.insert(id.clone(), (ticket, job));
            self.queued.push_back((id, ticket));
        }
    }

    fn update(&mut self, id: BookId, job: Option<BackgroundArtifactJob>) {
        let Some(job) = job else {
            self.jobs.remove(&id);
            self.scheduled_ids.remove(&id);
            self.suppressed_ids.insert(id);
            return;
        };

        self.suppressed_ids.remove(&id);
        self.scheduled_ids.insert(id.clone());
        let ticket = self.next_ticket();
        self.jobs.insert(id.clone(), (ticket, job));
        self.queued.push_back((id, ticket));
    }

    fn pop_next(&mut self) -> Option<BackgroundArtifactJob> {
        while let Some((id, ticket)) = self.queued.pop_front() {
            let Some((current_ticket, _)) = self.jobs.get(&id) else {
                continue;
            };
            if *current_ticket != ticket {
                continue;
            }
            return self.jobs.remove(&id).map(|(_, job)| job);
        }
        None
    }

    fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}

struct BackgroundSchedulerArtifactIds {
    visible: Arc<Mutex<HashSet<BookId>>>,
    prefetch: Arc<Mutex<HashSet<BookId>>>,
}

enum WorkerReq {
    Task(ThumbTask, u64, RequestOrigin),
    PageMapOnly(ThumbTask, u64),
    PruneObsoleteArtifacts {
        id: BookId,
        source_path: Arc<Path>,
        source_revision: SourceRevision,
        task_artifact_generation: u64,
        task_book_artifact_generation: u64,
    },
    PruneVideoObsoleteArtifacts {
        id: BookId,
        source_path: Arc<Path>,
        source_revision: SourceRevision,
        task_artifact_generation: u64,
        task_book_artifact_generation: u64,
    },
    ClearPending,
    ClearCaches {
        retired_artifact_generation: u64,
    },
    RemoveArchiveCache {
        id: BookId,
        retired_book_artifact_generation: Option<u64>,
    },
    RemoveVideoCache {
        id: BookId,
        retired_book_artifact_generation: Option<u64>,
    },
    Shutdown,
}

enum VideoReq {
    Task(VideoThumbTask, u64, RequestOrigin),
    ClearCache,
    RemoveCache(BookId),
    Shutdown,
}

struct DisplayThumbMailbox {
    state: Mutex<DisplayThumbMailboxState>,
    wake: Notify,
    lanes: Arc<ThumbnailLaneState>,
}

struct DisplayThumbMailboxState {
    pending_visible: VecDeque<(ThumbTask, u64)>,
    pending_prefetch: VecDeque<(ThumbTask, u64)>,
    dispatching: HashSet<ThumbTaskKey>,
    suppressed_dispatch: HashSet<ThumbTaskKey>,
    closed: bool,
}

impl DisplayThumbMailbox {
    fn new(lanes: Arc<ThumbnailLaneState>) -> Self {
        Self {
            state: Mutex::new(DisplayThumbMailboxState {
                pending_visible: VecDeque::new(),
                pending_prefetch: VecDeque::new(),
                dispatching: HashSet::new(),
                suppressed_dispatch: HashSet::new(),
                closed: false,
            }),
            wake: Notify::new(),
            lanes,
        }
    }

    fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.closed {
            return;
        }
        let pending_count = state.pending_visible.len() + state.pending_prefetch.len();
        state.pending_visible.clear();
        state.pending_prefetch.clear();
        let dispatching = state.dispatching.iter().cloned().collect::<Vec<_>>();
        state.suppressed_dispatch.extend(dispatching);
        for _ in 0..pending_count {
            self.lanes
                .retire_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
        drop(state);
        self.wake.notify_waiters();
    }

    fn reconcile(
        &self,
        visible_tasks: Vec<(ThumbTask, u64)>,
        prefetch_tasks: Vec<(ThumbTask, u64)>,
        in_flight: &HashSet<ThumbTaskKey>,
        result_pending: &HashSet<ThumbTaskKey>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.closed {
            return;
        }
        let mut next_visible = VecDeque::new();
        let mut next_prefetch = VecDeque::new();
        let mut next_keys = HashSet::new();
        for (tasks, next) in [
            (visible_tasks, &mut next_visible),
            (prefetch_tasks, &mut next_prefetch),
        ] {
            for (task, generation) in tasks {
                let key = ThumbTaskKey::from_task(&task, generation);
                state.suppressed_dispatch.remove(&key);
                if !next_keys.insert(key.clone())
                    || in_flight.contains(&key)
                    || result_pending.contains(&key)
                    || state.dispatching.contains(&key)
                {
                    continue;
                }
                next.push_back((task, generation));
            }
        }

        let queue_matches = |old: &VecDeque<_>, new: &VecDeque<_>| {
            old.len() == new.len()
                && old.iter().zip(new.iter()).all(
                    |((old_task, old_generation), (new_task, new_generation))| {
                        old_generation == new_generation
                            && ThumbTaskKey::from_task(old_task, *old_generation)
                                == ThumbTaskKey::from_task(new_task, *new_generation)
                    },
                )
        };
        let unchanged = queue_matches(&state.pending_visible, &next_visible)
            && queue_matches(&state.pending_prefetch, &next_prefetch);
        if unchanged {
            return;
        }

        let old_count = state.pending_visible.len() + state.pending_prefetch.len();
        let next_count = next_visible.len() + next_prefetch.len();
        for _ in 0..old_count.saturating_sub(next_count) {
            self.lanes
                .retire_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
        for _ in 0..next_count.saturating_sub(old_count) {
            self.lanes
                .mark_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
        state.pending_visible = next_visible;
        state.pending_prefetch = next_prefetch;
        drop(state);
        self.wake.notify_waiters();
    }

    fn remove_by_book_id(&self, id: &BookId) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.closed {
            return;
        }
        let pending_before = state.pending_visible.len() + state.pending_prefetch.len();
        state
            .pending_visible
            .retain(|(task, _)| task.book_id != *id);
        state
            .pending_prefetch
            .retain(|(task, _)| task.book_id != *id);
        for key in state
            .dispatching
            .iter()
            .filter(|key| key.book_id == *id)
            .cloned()
            .collect::<Vec<_>>()
        {
            state.suppressed_dispatch.insert(key);
        }
        let pending_after = state.pending_visible.len() + state.pending_prefetch.len();
        let removed = pending_before.saturating_sub(pending_after);
        for _ in 0..removed {
            self.lanes
                .retire_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
        drop(state);
        self.wake.notify_waiters();
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.closed {
            return;
        }
        let pending_count = state.pending_visible.len() + state.pending_prefetch.len();
        for _ in 0..pending_count {
            self.lanes
                .retire_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
        state.pending_visible.clear();
        state.pending_prefetch.clear();
        let dispatching = state.dispatching.iter().cloned().collect::<Vec<_>>();
        state.suppressed_dispatch.extend(dispatching);
        state.closed = true;
        drop(state);
        self.wake.notify_waiters();
    }

    fn take_next(&self) -> Option<(ThumbTask, u64)> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let task = state
            .pending_visible
            .pop_front()
            .or_else(|| state.pending_prefetch.pop_front());
        if let Some((task, generation)) = task.as_ref() {
            let key = ThumbTaskKey::from_task(task, *generation);
            state.dispatching.insert(key);
            self.lanes
                .retire_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
        drop(state);
        if task.is_some() {
            self.wake.notify_waiters();
        }
        task
    }

    fn finish_dispatch(&self, key: &ThumbTaskKey) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.dispatching.remove(key);
        state.suppressed_dispatch.remove(key)
    }

    fn dispatch_is_suppressed(&self, key: &ThumbTaskKey) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .suppressed_dispatch
            .contains(key)
    }

    fn acknowledge_result(&self, key: &ThumbTaskKey) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let pending_before = state.pending_visible.len() + state.pending_prefetch.len();
        state
            .pending_visible
            .retain(|(task, generation)| ThumbTaskKey::from_task(task, *generation) != *key);
        state
            .pending_prefetch
            .retain(|(task, generation)| ThumbTaskKey::from_task(task, *generation) != *key);
        let pending_after = state.pending_visible.len() + state.pending_prefetch.len();
        let removed = pending_before.saturating_sub(pending_after);
        for _ in 0..removed {
            self.lanes
                .retire_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
        if state.dispatching.contains(key) {
            state.suppressed_dispatch.insert(key.clone());
        }
        drop(state);
        if removed > 0 {
            self.wake.notify_waiters();
        }
    }

    fn has_pending(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        !state.pending_visible.is_empty() || !state.pending_prefetch.is_empty()
    }

    fn is_closed(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.closed
    }
}

enum PreviewCommand {
    StartVideo {
        task: VideoPreviewTask,
        cancel_epoch: u64,
    },
    StartAnimated(AnimatedPreviewTask),
    AnimatedScrub(AnimatedPreviewTask),
    AnimatedScrubAbandon {
        session_id: u64,
        buckets: u64,
    },
    AnimatedAuto(AnimatedPreviewTask),
    StartStatic(StaticPreviewTask),
    VideoScene {
        session_id: u64,
        scene_percent: u8,
    },
    StaticPage(StaticPreviewTask),
    Stop,
    Shutdown,
}

struct PreviewControl {
    state: Mutex<PreviewControlState>,
    wake: Condvar,
    cancel_epoch: AtomicU64,
}

struct PreviewControlState {
    pending: Option<PreviewCommand>,
    closed: bool,
}

impl PreviewControl {
    fn new() -> Self {
        Self {
            state: Mutex::new(PreviewControlState {
                pending: None,
                closed: false,
            }),
            wake: Condvar::new(),
            cancel_epoch: AtomicU64::new(0),
        }
    }

    fn submit(&self, mut command: PreviewCommand) -> bool {
        let advances_cancel_epoch = matches!(
            &command,
            PreviewCommand::StartVideo { .. }
                | PreviewCommand::StartAnimated(_)
                | PreviewCommand::StartStatic(_)
                | PreviewCommand::Stop
                | PreviewCommand::Shutdown
        );
        let cancel_epoch =
            advances_cancel_epoch.then(|| self.cancel_epoch.fetch_add(1, Ordering::AcqRel) + 1);
        if let (Some(epoch), PreviewCommand::StartVideo { cancel_epoch, .. }) =
            (cancel_epoch, &mut command)
        {
            *cancel_epoch = epoch;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.closed {
            return false;
        }
        // A preview command is replaceable state, not a queue. This keeps old scene
        // requests from accumulating while a blocking decode is finishing.
        state.pending = Some(command);
        self.wake.notify_one();
        true
    }

    fn submit_if_idle(&self, command: PreviewCommand) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.closed || state.pending.is_some() {
            return false;
        }
        state.pending = Some(command);
        self.wake.notify_one();
        true
    }

    fn cancel_pending_animated_scrub(&self, session_id: u64, bucket: u16) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let should_cancel = matches!(
            state.pending.as_ref(),
            Some(PreviewCommand::AnimatedScrub(task))
                if task.session_id == session_id && task.scrub_bucket == Some(bucket)
        );
        if should_cancel {
            state.pending = None;
            self.wake.notify_one();
        }
        should_cancel
    }

    fn shutdown(&self) {
        self.cancel_epoch.fetch_add(1, Ordering::AcqRel);
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.closed = true;
        state.pending = Some(PreviewCommand::Shutdown);
        self.wake.notify_one();
    }

    fn take(&self) -> PreviewCommand {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if let Some(command) = state.pending.take() {
                return command;
            }
            if state.closed {
                return PreviewCommand::Shutdown;
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn take_pending(&self) -> Option<PreviewCommand> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .pending
            .take()
            .or_else(|| state.closed.then_some(PreviewCommand::Shutdown))
    }

    fn wait_until(&self, deadline: Instant) -> PreviewWait {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if let Some(command) = state.pending.take() {
                return PreviewWait::Command(command);
            }
            if state.closed {
                return PreviewWait::Command(PreviewCommand::Shutdown);
            }
            let now = Instant::now();
            if now >= deadline {
                return PreviewWait::Deadline;
            }
            let timeout = deadline.saturating_duration_since(now);
            let (next_state, result) = self
                .wake
                .wait_timeout(state, timeout)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next_state;
            if result.timed_out() {
                return PreviewWait::Deadline;
            }
        }
    }
}

enum PreviewWait {
    Command(PreviewCommand),
    Deadline,
}

fn submit_animated_preview_scrub(
    preview_control: &PreviewControl,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    mut task: AnimatedPreviewTask,
    abandon_bucket_mask: u64,
) {
    clear_animated_preview_result(animated_result);
    task.abandon_bucket_mask = abandon_bucket_mask;
    preview_control.submit(PreviewCommand::AnimatedScrub(task));
}

enum VideoLoopEvent {
    TaskFinished(Option<Result<(), tokio::task::JoinError>>),
    VisibleRequest(Option<VideoReq>),
    BackgroundRequest(Option<VideoReq>),
}

fn background_artifact_is_visible(
    visible_artifact_ids: &Arc<Mutex<HashSet<BookId>>>,
    id: &BookId,
) -> bool {
    visible_artifact_ids
        .lock()
        .map(|ids| ids.contains(id))
        .unwrap_or(false)
}

impl ThumbWorker {
    fn stamp_background_artifact_job_generations(
        &self,
        mut job: BackgroundArtifactJob,
    ) -> BackgroundArtifactJob {
        match &mut job {
            BackgroundArtifactJob::Image { task, .. } => {
                task.book_artifact_generation = current_book_artifact_generation(
                    &self.book_artifact_generations,
                    &task.book_id,
                );
                task.thumbnail_generation =
                    current_thumbnail_generation(&self.thumbnail_generations, &task.book_id);
            }
            BackgroundArtifactJob::Video(task) => {
                task.book_artifact_generation = current_book_artifact_generation(
                    &self.book_artifact_generations,
                    &task.book_id,
                );
            }
        }
        job
    }

    fn stamp_background_artifact_jobs(
        &self,
        jobs: Vec<BackgroundArtifactJob>,
    ) -> Vec<BackgroundArtifactJob> {
        jobs.into_iter()
            .map(|job| self.stamp_background_artifact_job_generations(job))
            .collect()
    }

    pub fn spawn(repaint: RepaintNotifier, artifact_gate: Arc<RwLock<()>>) -> Self {
        let base_goal = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(2, 8);
        let (req_tx, req_rx) = tokio::sync::mpsc::unbounded_channel::<WorkerReq>();
        let (video_req_tx, video_req_rx) = tokio::sync::mpsc::unbounded_channel::<VideoReq>();
        let (video_background_req_tx, video_background_req_rx) =
            tokio::sync::mpsc::unbounded_channel::<VideoReq>();
        let (raw_resp_tx, resp_rx) = std::sync::mpsc::channel::<WorkerMsg>();
        let (background_scheduler_tx, background_scheduler_rx) =
            std::sync::mpsc::channel::<BackgroundSchedulerCommand>();
        let generation = Arc::new(AtomicU64::new(0));
        let artifact_generation = Arc::new(AtomicU64::new(0));
        let display_result_pending = Arc::new(Mutex::new(HashSet::new()));
        let resp_tx = ThumbResultSender {
            inner: raw_resp_tx,
            display_result_pending: Arc::clone(&display_result_pending),
        };
        let book_artifact_generations = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let thumbnail_generations = Arc::new(Mutex::new(HashMap::new()));
        let artifact_failure_cache = match ArtifactFailureDiskCache::open(
            ArtifactFailureDiskCache::default_root(),
        )
        .or_else(|_| {
            ArtifactFailureDiskCache::open(
                std::env::temp_dir()
                    .join(crate::app_identity::app_data_dir())
                    .join("artifact_failures"),
            )
        }) {
            Ok(cache) => Some(Arc::new(cache)),
            Err(error) => {
                tracing::warn!(
                    "artifact failure cache open failed; continuing without failure suppression: {error}"
                );
                None
            }
        };
        let mem_cache = Arc::new(ThumbMemCache::new(THUMB_MEM_CACHE_MAX_BYTES));
        let in_flight = Arc::new(Mutex::new(HashSet::new()));
        let lanes = Arc::new(ThumbnailLaneState::new(base_goal));
        let display_mailbox = Arc::new(DisplayThumbMailbox::new(Arc::clone(&lanes)));
        let preview_control = Arc::new(PreviewControl::new());
        let animated_result = Arc::new(Mutex::new(None));
        let visible_artifact_ids = Arc::new(Mutex::new(HashSet::new()));
        let prefetch_artifact_ids = Arc::new(Mutex::new(HashSet::new()));
        let background_scheduler_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let background_scheduler_handle = thread::Builder::new()
            .name("thumb-background-scheduler".into())
            .spawn({
                let req_tx = req_tx.clone();
                let video_background_req_tx = video_background_req_tx.clone();
                let generation = Arc::clone(&generation);
                let lanes = Arc::clone(&lanes);
                let visible_artifact_ids = Arc::clone(&visible_artifact_ids);
                let prefetch_artifact_ids = Arc::clone(&prefetch_artifact_ids);
                let background_scheduler_ready = Arc::clone(&background_scheduler_ready);
                move || {
                    background_scheduler_loop(
                        background_scheduler_rx,
                        req_tx,
                        video_background_req_tx,
                        generation,
                        lanes,
                        BackgroundSchedulerArtifactIds {
                            visible: visible_artifact_ids,
                            prefetch: prefetch_artifact_ids,
                        },
                        background_scheduler_ready,
                    )
                }
            })
            .ok();
        let normal_resp_tx = resp_tx.clone();
        let preview_resp_tx = resp_tx.clone();
        let normal_repaint = repaint.clone();

        std::thread::Builder::new()
            .name("thumb-worker".into())
            .spawn({
                let generation = Arc::clone(&generation);
                let artifact_generation = Arc::clone(&artifact_generation);
                let book_artifact_generations = Arc::clone(&book_artifact_generations);
                let thumbnail_generations = Arc::clone(&thumbnail_generations);
                let artifact_failure_cache = artifact_failure_cache.as_ref().map(Arc::clone);
                let mem_cache = Arc::clone(&mem_cache);
                let in_flight = Arc::clone(&in_flight);
                let artifact_gate = Arc::clone(&artifact_gate);
                let lanes = Arc::clone(&lanes);
                let display_mailbox = Arc::clone(&display_mailbox);
                let visible_artifact_ids = Arc::clone(&visible_artifact_ids);
                let req_tx = req_tx.clone();
                move || {
                    worker_main(WorkerMainContext {
                        req_rx,
                        video_req_rx,
                        video_background_req_rx,
                        req_tx,
                        resp_tx: normal_resp_tx,
                        repaint: normal_repaint,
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
                    })
                }
            })
            .map_err(|e| {
                tracing::error!("failed to spawn thumb-worker thread: {e}");
                e
            })
            .ok();

        std::thread::Builder::new()
            .name("preview-worker".into())
            .spawn({
                let preview_control = Arc::clone(&preview_control);
                let animated_result = Arc::clone(&animated_result);
                move || preview_worker(preview_control, preview_resp_tx, animated_result, repaint)
            })
            .map_err(|e| {
                tracing::error!("failed to spawn preview-worker thread: {e}");
                e
            })
            .ok();

        Self {
            req_tx,
            video_req_tx,
            video_background_req_tx,
            resp_rx: std::sync::Mutex::new(resp_rx),
            generation,
            artifact_generation,
            book_artifact_generations,
            thumbnail_generations,
            artifact_failure_cache,
            artifact_gate,
            mem_cache,
            in_flight,
            display_result_pending,
            lanes,
            display_mailbox,
            preview_control,
            animated_result,
            visible_artifact_ids,
            prefetch_artifact_ids,
            background_scheduler_ready,
            background_scheduler_tx,
            background_scheduler_handle: Mutex::new(background_scheduler_handle),
        }
    }

    pub fn request(&self, mut task: ThumbTask) {
        task.book_artifact_generation =
            current_book_artifact_generation(&self.book_artifact_generations, &task.book_id);
        task.thumbnail_generation =
            current_thumbnail_generation(&self.thumbnail_generations, &task.book_id);
        let generation = self.generation.load(Ordering::Relaxed);
        self.lanes
            .mark_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        if self
            .req_tx
            .send(WorkerReq::Task(task, generation, RequestOrigin::Visible))
            .is_err()
        {
            self.lanes
                .retire_request_pending(ThumbnailLane::Image, RequestOrigin::Visible);
        }
    }

    pub fn display_request_key(&self, task: &ThumbTask) -> ThumbTaskKey {
        let mut task = task.clone();
        task.book_artifact_generation =
            current_book_artifact_generation(&self.book_artifact_generations, &task.book_id);
        task.thumbnail_generation =
            current_thumbnail_generation(&self.thumbnail_generations, &task.book_id);
        ThumbTaskKey::from_task(&task, self.generation.load(Ordering::Relaxed))
    }

    pub fn is_display_request_owned(&self, key: &ThumbTaskKey) -> bool {
        let pending_guard = self
            .display_result_pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let pending = pending_guard.contains(key);
        drop(pending_guard);
        if pending {
            return true;
        }
        let in_flight_guard = self
            .in_flight
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let in_flight = in_flight_guard
            .iter()
            .any(|(active_key, _)| active_key == key);
        drop(in_flight_guard);
        if in_flight {
            return true;
        }
        let state = self
            .display_mailbox
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.dispatching.contains(key)
            || state
                .pending_visible
                .iter()
                .chain(state.pending_prefetch.iter())
                .any(|(task, generation)| ThumbTaskKey::from_task(task, *generation) == *key)
    }

    pub fn is_display_request_in_flight(&self, key: &ThumbTaskKey) -> bool {
        let in_flight_guard = self.in_flight.lock().unwrap_or_else(|error| {
            tracing::error!("thumb worker in-flight mutex poisoned; recovering state");
            error.into_inner()
        });
        in_flight_guard
            .iter()
            .any(|(active_key, _)| active_key == key)
    }

    pub fn acknowledge_display_result(&self, key: &ThumbTaskKey) {
        self.display_mailbox.acknowledge_result(key);
        self.display_result_pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(key);
    }

    pub fn reconcile_display_tasks(
        &self,
        visible_tasks: Vec<ThumbTask>,
        prefetch_tasks: Vec<ThumbTask>,
    ) -> Vec<ThumbTaskKey> {
        let generation = self.generation.load(Ordering::Relaxed);
        let prepare_tasks = |tasks: Vec<ThumbTask>| {
            tasks
                .into_iter()
                .map(|mut task| {
                    task.book_artifact_generation = current_book_artifact_generation(
                        &self.book_artifact_generations,
                        &task.book_id,
                    );
                    task.thumbnail_generation =
                        current_thumbnail_generation(&self.thumbnail_generations, &task.book_id);
                    task
                })
                .collect::<Vec<_>>()
        };
        let visible_tasks = prepare_tasks(visible_tasks);
        let prefetch_tasks = prepare_tasks(prefetch_tasks);
        let request_keys = visible_tasks
            .iter()
            .chain(prefetch_tasks.iter())
            .map(|task| ThumbTaskKey::from_task(task, generation))
            .collect::<Vec<_>>();
        let in_flight_guard = self.in_flight.lock().unwrap_or_else(|error| {
            tracing::error!("thumb worker in-flight mutex poisoned; recovering state");
            error.into_inner()
        });
        let in_flight = in_flight_guard
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<HashSet<_>>();
        drop(in_flight_guard);
        let pending_guard = self
            .display_result_pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let result_pending = pending_guard.clone();
        drop(pending_guard);
        self.display_mailbox.reconcile(
            visible_tasks
                .into_iter()
                .map(|task| (task, generation))
                .collect(),
            prefetch_tasks
                .into_iter()
                .map(|task| (task, generation))
                .collect(),
            &in_flight,
            &result_pending,
        );
        request_keys
    }

    pub(crate) fn replace_background_artifact_jobs(
        &self,
        jobs: Vec<BackgroundArtifactJob>,
        plan_revision: u64,
    ) {
        let generation = self.generation.load(Ordering::Relaxed);
        let jobs = self.stamp_background_artifact_jobs(jobs);
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::Replace {
                jobs,
                generation,
                plan_revision,
            });
    }

    pub(crate) fn append_background_artifact_jobs(
        &self,
        jobs: Vec<BackgroundArtifactJob>,
        plan_revision: u64,
    ) {
        let jobs = self.stamp_background_artifact_jobs(jobs);
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::Append {
                jobs,
                plan_revision,
            });
    }

    pub(crate) fn update_background_artifact_job(
        &self,
        id: BookId,
        job: Option<BackgroundArtifactJob>,
        plan_revision: u64,
    ) {
        let job = job.map(|job| self.stamp_background_artifact_job_generations(job));
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::Update {
                id,
                job,
                plan_revision,
            });
    }

    pub(crate) fn set_visible_artifact_ids(&self, ids: HashSet<BookId>) {
        if let Ok(mut visible) = self.visible_artifact_ids.lock() {
            *visible = ids.clone();
        }
        self.background_scheduler_ready
            .store(true, Ordering::Release);
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::SetVisible(ids));
    }

    pub(crate) fn set_prefetch_artifact_ids(&self, ids: HashSet<BookId>) {
        if let Ok(mut prefetch) = self.prefetch_artifact_ids.lock() {
            *prefetch = ids.clone();
        }
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::SetPrefetch(ids));
    }

    pub(crate) fn is_artifact_visible(&self, id: &BookId) -> bool {
        background_artifact_is_visible(&self.visible_artifact_ids, id)
    }

    pub(crate) fn is_book_artifact_current(&self, id: &BookId, expected: u64) -> bool {
        current_book_artifact_generation(&self.book_artifact_generations, id) == expected
    }

    pub(crate) fn is_thumbnail_current(&self, id: &BookId, expected: u64) -> bool {
        current_thumbnail_generation(&self.thumbnail_generations, id) == expected
    }

    /// Invalidate image thumbnail state without changing Page Map generations or coordinator state.
    pub fn invalidate_book_thumbnail(&self, id: BookId) {
        {
            let _gate = self.artifact_gate.write();
            invalidate_thumbnail_generation(&self.thumbnail_generations, &id);
            self.mem_cache.remove_by_book_id(&id);
        }
        self.display_mailbox.remove_by_book_id(&id);
        // A running decode still owns its flight until its guard drops. The
        // incremented thumbnail generation gives a replacement request a new key.
    }

    pub fn request_video(&self, mut task: VideoThumbTask) {
        task.book_artifact_generation =
            current_book_artifact_generation(&self.book_artifact_generations, &task.book_id);
        let generation = self.generation.load(Ordering::Relaxed);
        tracing::debug!(
            id = %task.book_id.0.to_hex(),
            path = %task.path.display(),
            width = task.target_width,
            "video thumb request"
        );
        self.lanes
            .mark_request_pending(ThumbnailLane::Video, RequestOrigin::Visible);
        if self
            .video_req_tx
            .send(VideoReq::Task(task, generation, RequestOrigin::Visible))
            .is_err()
        {
            self.lanes
                .retire_request_pending(ThumbnailLane::Video, RequestOrigin::Visible);
        }
    }

    pub fn start_video_preview(&self, task: VideoPreviewTask) -> bool {
        let revision = SourceRevision::from_file_state(task.expected_size, task.expected_modified);
        if self.artifact_failure_cache.as_ref().is_some_and(|cache| {
            cache.has_failure_for_revision(&task.book_id, &revision, ArtifactKind::Thumbnail)
        }) {
            tracing::debug!(
                id = %task.book_id.0.to_hex(),
                "video preview suppressed by thumbnail failure cache"
            );
            clear_animated_preview_result(&self.animated_result);
            self.preview_control.submit(PreviewCommand::Stop);
            return false;
        }
        clear_animated_preview_result(&self.animated_result);
        self.preview_control.submit(PreviewCommand::StartVideo {
            task,
            cancel_epoch: 0,
        })
    }

    pub fn start_animated_preview(&self, task: AnimatedPreviewTask) {
        clear_animated_preview_result(&self.animated_result);
        self.preview_control
            .submit(PreviewCommand::StartAnimated(task));
    }

    pub fn request_animated_preview_scrub_with_abandon(
        &self,
        task: AnimatedPreviewTask,
        abandon_bucket_mask: u64,
    ) {
        submit_animated_preview_scrub(
            &self.preview_control,
            &self.animated_result,
            task,
            abandon_bucket_mask,
        );
    }

    pub fn cancel_animated_preview_scrub(&self, session_id: u64, bucket: u16) -> bool {
        self.preview_control
            .cancel_pending_animated_scrub(session_id, bucket)
    }

    pub fn abandon_animated_preview_scrub(&self, session_id: u64, buckets: u64) -> bool {
        self.preview_control
            .submit_if_idle(PreviewCommand::AnimatedScrubAbandon {
                session_id,
                buckets,
            })
    }

    pub fn resume_animated_preview_auto(&self, task: AnimatedPreviewTask) {
        clear_animated_preview_result(&self.animated_result);
        self.preview_control
            .submit(PreviewCommand::AnimatedAuto(task));
    }

    pub fn start_static_preview(&self, task: StaticPreviewTask) {
        clear_animated_preview_result(&self.animated_result);
        self.preview_control
            .submit(PreviewCommand::StartStatic(task));
    }

    pub fn request_video_preview_scene(&self, session_id: u64, scene_percent: u8) {
        self.preview_control.submit(PreviewCommand::VideoScene {
            session_id,
            scene_percent,
        });
    }

    pub fn request_static_preview_page(&self, task: StaticPreviewTask) {
        self.preview_control
            .submit(PreviewCommand::StaticPage(task));
    }

    pub fn stop_preview(&self) {
        clear_animated_preview_result(&self.animated_result);
        self.preview_control.submit(PreviewCommand::Stop);
    }

    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub fn current_artifact_generation(&self) -> u64 {
        self.artifact_generation.load(Ordering::Relaxed)
    }

    pub(crate) fn update_global_goal_for_library(&self, path: &Path, medium: StorageMedium) {
        self.lanes.update_global_goal(path, medium);
    }

    pub fn clear_pending_tasks(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.background_scheduler_ready
            .store(false, Ordering::Release);
        self.stop_preview();
        self.display_mailbox.clear();
        if let Ok(mut visible) = self.visible_artifact_ids.lock() {
            visible.clear();
        }
        if let Ok(mut prefetch) = self.prefetch_artifact_ids.lock() {
            prefetch.clear();
        }
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::Clear);
        let _ = self.req_tx.send(WorkerReq::ClearPending);
    }

    pub fn clear_cache_state(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let retired_artifact_generation = self.artifact_generation.fetch_add(1, Ordering::SeqCst);
        self.background_scheduler_ready
            .store(false, Ordering::Release);
        self.stop_preview();
        self.display_mailbox.clear();
        if let Ok(mut visible) = self.visible_artifact_ids.lock() {
            visible.clear();
        }
        if let Ok(mut prefetch) = self.prefetch_artifact_ids.lock() {
            prefetch.clear();
        }
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::Clear);
        let _ = self.req_tx.send(WorkerReq::ClearCaches {
            retired_artifact_generation,
        });
        let _ = self.video_req_tx.send(VideoReq::ClearCache);
    }

    pub fn remove_book_cache(&self, id: BookId) {
        let retired_book_artifact_generation =
            invalidate_book_artifact_generation(&self.book_artifact_generations, &id);
        self.display_mailbox.remove_by_book_id(&id);
        let _ = self.req_tx.send(WorkerReq::RemoveArchiveCache {
            id,
            retired_book_artifact_generation,
        });
    }

    pub fn remove_video_cache(&self, id: BookId) {
        let retired_book_artifact_generation =
            invalidate_book_artifact_generation(&self.book_artifact_generations, &id);
        self.stop_preview();
        let _ = self.req_tx.send(WorkerReq::RemoveVideoCache {
            id: id.clone(),
            retired_book_artifact_generation,
        });
        let _ = self.video_req_tx.send(VideoReq::RemoveCache(id.clone()));
    }

    pub fn shutdown(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        clear_animated_preview_result(&self.animated_result);
        self.display_mailbox.close();
        let _ = self
            .background_scheduler_tx
            .send(BackgroundSchedulerCommand::Shutdown);
        if let Ok(mut handle) = self.background_scheduler_handle.lock()
            && let Some(handle) = handle.take()
        {
            let _ = handle.join();
        }
        let _ = self.req_tx.send(WorkerReq::Shutdown);
        let _ = self.video_req_tx.send(VideoReq::Shutdown);
        let _ = self.video_background_req_tx.send(VideoReq::Shutdown);
        self.preview_control.shutdown();
    }

    pub fn try_recv(&self) -> Option<WorkerMsg> {
        let normal = match self.resp_rx.lock() {
            Ok(rx) => rx.try_recv().ok(),
            Err(_) => {
                tracing::error!("thumb worker resp_rx mutex poisoned");
                None
            }
        };
        if let Some(message) = normal {
            return Some(message);
        }
        match self.animated_result.lock() {
            Ok(mut result) => result.take(),
            Err(_) => {
                tracing::error!("thumb worker animated result mutex poisoned");
                None
            }
        }
    }
}

impl Drop for ThumbWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ── ワーカースレッド本体 ──────────────────────────────────────────────────────

struct WorkerMainContext {
    req_rx: tokio::sync::mpsc::UnboundedReceiver<WorkerReq>,
    video_req_rx: tokio::sync::mpsc::UnboundedReceiver<VideoReq>,
    video_background_req_rx: tokio::sync::mpsc::UnboundedReceiver<VideoReq>,
    req_tx: tokio::sync::mpsc::UnboundedSender<WorkerReq>,
    resp_tx: ThumbResultSender,
    repaint: RepaintNotifier,
    generation: Arc<AtomicU64>,
    artifact_generation: Arc<AtomicU64>,
    book_artifact_generations: BookArtifactGenerations,
    thumbnail_generations: ThumbnailGenerations,
    artifact_failure_cache: Option<Arc<ArtifactFailureDiskCache>>,
    mem_cache: Arc<ThumbMemCache>,
    in_flight: Arc<Mutex<HashSet<(ThumbTaskKey, u64)>>>,
    artifact_gate: Arc<RwLock<()>>,
    lanes: Arc<ThumbnailLaneState>,
    display_mailbox: Arc<DisplayThumbMailbox>,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
    base_goal: usize,
}

#[path = "thumb_worker/worker_main.rs"]
mod worker_main;
use worker_main::{
    clear_thumbnail_failure_for_video, mark_thumbnail_failure_for_video, worker_main,
};
#[path = "thumb_worker/preview_sessions.rs"]
mod preview_sessions;
use preview_sessions::*;

fn open_animated_preview_session(
    task: AnimatedPreviewTask,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) -> Option<AnimatedPreviewSession> {
    if !animated_preview_file_snapshot_matches(&task) {
        send_animated_preview_stale(&task, 0, animated_result, repaint);
        return None;
    }
    let raw = match read_thumb_source_bytes(&task.path) {
        Ok(raw) => raw,
        Err(error) => {
            tracing::debug!(
                id = %task.book_id.0.to_hex(),
                path = %task.path.display(),
                error = %error,
                "animated preview source read failed"
            );
            send_animated_preview_failed(&task, 0, animated_result, repaint);
            return None;
        }
    };
    if !animated_preview_file_snapshot_matches(&task) {
        send_animated_preview_stale(&task, 0, animated_result, repaint);
        return None;
    }
    let fmt = ImageFormatHint::from_magic(raw.as_ref());
    if !img::is_animated_image_bytes(raw.clone(), fmt.clone()).unwrap_or(false) {
        send_animated_preview_unavailable(&task, animated_result, repaint);
        return None;
    }
    let source = match img::AnimationFrameSource::new_bytes(raw.clone(), fmt) {
        Ok(source) => source,
        Err(error) => {
            tracing::debug!(
                id = %task.book_id.0.to_hex(),
                path = %task.path.display(),
                error = %error,
                "animated preview decoder open failed"
            );
            send_animated_preview_failed(&task, 0, animated_result, repaint);
            return None;
        }
    };
    Some(AnimatedPreviewSession {
        task,
        raw,
        source,
        scrub_source: None,
        scrub_timeline_source: None,
        scrub_timeline_builder: None,
        scrub_timeline: None,
        scrub_next_frame_index: 0,
        scrub_snapshots: std::array::from_fn(|_| None),
        last_successful_scrub_bucket: None,
        next_due: None,
        next_frame_index: 0,
    })
}

fn animated_preview_session_matches(
    session: &AnimatedPreviewSession,
    task: &AnimatedPreviewTask,
) -> bool {
    session.task.session_id == task.session_id
        && session.task.book_id == task.book_id
        && session.task.path.as_ref() == task.path.as_ref()
        && session.task.target_width == task.target_width
        && session.task.expected_size == task.expected_size
        && session.task.expected_modified == task.expected_modified
        && session.task.scrub_bucket_count == task.scrub_bucket_count
}

fn should_skip_animated_scrub_command(
    current_task_bucket: Option<u16>,
    last_successful_bucket: Option<u16>,
    requested_bucket: Option<u16>,
) -> bool {
    requested_bucket.is_some()
        && current_task_bucket == requested_bucket
        && last_successful_bucket == requested_bucket
}

fn clear_abandoned_scrub_guard(
    current_task_bucket: Option<u16>,
    last_successful_bucket: Option<u16>,
    abandoned_bucket_mask: u64,
) -> Option<u16> {
    if current_task_bucket.is_some()
        && current_task_bucket == last_successful_bucket
        && current_task_bucket
            .is_some_and(|bucket| scrub_bucket_bit(bucket) & abandoned_bucket_mask != 0)
    {
        None
    } else {
        last_successful_bucket
    }
}

fn scrub_bucket_bit(bucket: u16) -> u64 {
    1u64.checked_shl(u32::from(bucket)).unwrap_or(0)
}

fn scrub_snapshot_slot(bucket: u16, bucket_count: u16) -> Option<usize> {
    if bucket_count == 0 || bucket >= bucket_count {
        return None;
    }
    let slot = usize::from(bucket);
    (slot < ANIMATED_PREVIEW_SCRUB_BUCKET_SLOTS).then_some(slot)
}

fn ensure_animated_preview_scrub_timeline(
    session: &mut AnimatedPreviewSession,
    control: &PreviewControl,
) -> anyhow::Result<ScrubTimelineProgress> {
    if session.scrub_timeline.is_some() {
        return Ok(ScrubTimelineProgress::Ready);
    }

    if session.scrub_timeline_source.is_none() {
        let fmt = ImageFormatHint::from_magic(session.raw.as_ref());
        session.scrub_timeline_source = Some(img::AnimationFrameSource::new_bytes(
            session.raw.clone(),
            fmt,
        )?);
    }

    if matches!(
        session.scrub_timeline_source.as_ref(),
        Some(img::AnimationFrameSource::WebP(_))
    ) {
        // WebP exposes delay metadata without decoding frames; preserve that
        // fast path rather than routing it through the GIF incremental builder.
        let durations = session
            .scrub_timeline_source
            .as_ref()
            .expect("scrub timeline source exists before metadata lookup")
            .frame_durations()?;
        let mut frame_starts_ms = Vec::with_capacity(durations.len());
        let mut total_duration_ms = 0_u64;
        for delay_ms in durations {
            frame_starts_ms.push(total_duration_ms);
            total_duration_ms = total_duration_ms
                .checked_add(u64::from(delay_ms))
                .ok_or_else(|| anyhow::anyhow!("animated image timeline duration overflowed"))?;
        }
        if frame_starts_ms.is_empty() || total_duration_ms == 0 {
            return Err(anyhow::anyhow!("animated image has no usable timeline"));
        }
        session.scrub_timeline = Some(AnimatedPreviewTimeline {
            frame_starts_ms,
            total_duration_ms,
        });
        session.scrub_timeline_source = None;
        return Ok(control
            .take_pending()
            .map_or(ScrubTimelineProgress::Ready, ScrubTimelineProgress::Command));
    }

    // zengif does not expose delay-only metadata. Decode one composited GIF
    // frame, retain only its delay, and discard its pixels at this boundary.
    let frame = session
        .scrub_timeline_source
        .as_mut()
        .expect("scrub timeline source exists before GIF frame decode")
        .next_frame()?;
    let Some(frame) = frame else {
        let builder = session
            .scrub_timeline_builder
            .take()
            .ok_or_else(|| anyhow::anyhow!("animated image has no usable timeline"))?;
        if builder.frame_starts_ms.is_empty() || builder.total_duration_ms == 0 {
            return Err(anyhow::anyhow!("animated image has no usable timeline"));
        }
        session.scrub_timeline = Some(AnimatedPreviewTimeline {
            frame_starts_ms: builder.frame_starts_ms,
            total_duration_ms: builder.total_duration_ms,
        });
        session.scrub_timeline_source = None;
        return Ok(ScrubTimelineProgress::Ready);
    };
    let delay_ms = frame.delay_ms;
    drop(frame);

    let builder =
        session
            .scrub_timeline_builder
            .get_or_insert_with(|| AnimatedPreviewTimelineBuilder {
                frame_starts_ms: Vec::new(),
                total_duration_ms: 0,
            });
    builder.frame_starts_ms.push(builder.total_duration_ms);
    builder.total_duration_ms = builder
        .total_duration_ms
        .checked_add(u64::from(delay_ms))
        .ok_or_else(|| anyhow::anyhow!("animated image timeline duration overflowed"))?;

    if let Some(command) = control.take_pending() {
        return Ok(ScrubTimelineProgress::Command(command));
    }
    let has_more_frames = session
        .scrub_timeline_source
        .as_ref()
        .expect("scrub timeline source exists after GIF frame decode")
        .has_more_frames();
    if has_more_frames {
        return Ok(ScrubTimelineProgress::Continue);
    }

    let builder = session
        .scrub_timeline_builder
        .take()
        .expect("GIF timeline builder exists after decoding a frame");
    if builder.frame_starts_ms.is_empty() || builder.total_duration_ms == 0 {
        return Err(anyhow::anyhow!("animated image has no usable timeline"));
    }
    session.scrub_timeline = Some(AnimatedPreviewTimeline {
        frame_starts_ms: builder.frame_starts_ms,
        total_duration_ms: builder.total_duration_ms,
    });
    session.scrub_timeline_source = None;
    Ok(ScrubTimelineProgress::Ready)
}

fn publish_animated_preview_snapshot(
    task: &AnimatedPreviewTask,
    snapshot: &AnimatedPreviewSnapshot,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) -> bool {
    if !animated_preview_file_snapshot_matches(task) {
        send_animated_preview_stale(task, snapshot.frame_index, animated_result, repaint);
        return false;
    }
    replace_animated_preview_result(
        animated_result,
        WorkerMsg::AnimatedPreviewReady(AnimatedPreviewReady {
            session_id: task.session_id,
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            frame_index: snapshot.frame_index,
            delay_ms: snapshot.delay_ms,
            scrub_bucket: task.scrub_bucket,
            abandon_ack_bucket_mask: task.abandon_bucket_mask,
            pixels: Arc::clone(&snapshot.pixels),
            width: snapshot.width,
            height: snapshot.height,
        }),
    );
    repaint.request_repaint();
    true
}

fn decode_animated_preview_scrub(
    session: &mut AnimatedPreviewSession,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
    control: &PreviewControl,
    deferred_command: &mut Option<PreviewCommand>,
) {
    let task = session.task.clone();
    let Some(bucket) = task.scrub_bucket else {
        return;
    };
    if !animated_preview_file_snapshot_matches(&task) {
        send_animated_preview_stale(&task, 0, animated_result, repaint);
        return;
    }
    if let Some(command) = control.take_pending() {
        *deferred_command = Some(command);
        return;
    }
    match ensure_animated_preview_scrub_timeline(session, control) {
        Ok(ScrubTimelineProgress::Command(command)) => {
            *deferred_command = Some(command);
            return;
        }
        Ok(ScrubTimelineProgress::Continue) => {
            *deferred_command = Some(PreviewCommand::AnimatedScrub(task));
            return;
        }
        Ok(ScrubTimelineProgress::Ready) => {}
        Err(_) => {
            send_animated_preview_failed(&task, 0, animated_result, repaint);
            return;
        }
    }
    if session.scrub_source.is_none() {
        let fmt = ImageFormatHint::from_magic(session.raw.as_ref());
        match img::AnimationFrameSource::new_bytes(session.raw.clone(), fmt) {
            Ok(source) => session.scrub_source = Some(source),
            Err(_) => {
                send_animated_preview_failed(&task, 0, animated_result, repaint);
                return;
            }
        }
    }
    let Some(bucket_slot) = scrub_snapshot_slot(bucket, task.scrub_bucket_count) else {
        send_animated_preview_failed(&task, 0, animated_result, repaint);
        return;
    };
    if let Some(snapshot) = session.scrub_snapshots[bucket_slot].clone() {
        if publish_animated_preview_snapshot(&task, &snapshot, animated_result, repaint) {
            session.last_successful_scrub_bucket = Some(bucket);
        }
        return;
    }
    let Some(frame_index) = session
        .scrub_timeline
        .as_ref()
        .and_then(|timeline| timeline.frame_index_for_bucket(bucket, task.scrub_bucket_count))
    else {
        send_animated_preview_failed(&task, 0, animated_result, repaint);
        return;
    };

    if frame_index < session.scrub_next_frame_index {
        if session
            .scrub_source
            .as_mut()
            .expect("scrub source exists after timeline initialization")
            .restart()
            .is_err()
        {
            send_animated_preview_failed(&task, frame_index, animated_result, repaint);
            return;
        }
        session.scrub_next_frame_index = 0;
    }

    let mut decoded_this_turn = 0usize;
    while session.scrub_next_frame_index <= frame_index {
        if !animated_preview_file_snapshot_matches(&task) {
            send_animated_preview_stale(
                &task,
                session.scrub_next_frame_index,
                animated_result,
                repaint,
            );
            return;
        }
        let current_frame_index = session.scrub_next_frame_index;
        let frame = session
            .scrub_source
            .as_mut()
            .expect("scrub source exists after timeline initialization")
            .next_frame();
        let Some(frame) = (match frame {
            Ok(frame) => frame,
            Err(_) => {
                send_animated_preview_failed(&task, current_frame_index, animated_result, repaint);
                return;
            }
        }) else {
            send_animated_preview_failed(&task, current_frame_index, animated_result, repaint);
            return;
        };

        let mut bucket_matches = [false; ANIMATED_PREVIEW_SCRUB_BUCKET_SLOTS];
        if let Some(timeline) = session.scrub_timeline.as_ref() {
            for candidate in 0..task
                .scrub_bucket_count
                .min(ANIMATED_PREVIEW_SCRUB_BUCKET_SLOTS as u16)
            {
                if timeline.frame_index_for_bucket(candidate, task.scrub_bucket_count)
                    == Some(current_frame_index)
                {
                    bucket_matches[usize::from(candidate)] = true;
                }
            }
        }
        if bucket_matches.iter().any(|matched| *matched) {
            let delay_ms = frame.delay_ms;
            let resized = match img::resize_to_width(frame.image, task.target_width as u32) {
                Ok(resized) => resized,
                Err(_) => {
                    send_animated_preview_failed(
                        &task,
                        current_frame_index,
                        animated_result,
                        repaint,
                    );
                    return;
                }
            };
            let snapshot = AnimatedPreviewSnapshot {
                pixels: Arc::from(resized.pixels),
                frame_index: current_frame_index,
                delay_ms,
                width: resized.width as u16,
                height: resized.height as u16,
            };
            for (slot, matched) in bucket_matches.into_iter().enumerate() {
                if matched {
                    session.scrub_snapshots[slot] = Some(snapshot.clone());
                }
            }
        } else {
            drop(frame.image);
        }
        session.scrub_next_frame_index = current_frame_index.saturating_add(1);
        decoded_this_turn = decoded_this_turn.saturating_add(1);

        if let Some(command) = control.take_pending() {
            *deferred_command = Some(command);
            return;
        }
        if decoded_this_turn >= ANIMATED_PREVIEW_SCRUB_FRAMES_PER_TURN
            && session.scrub_next_frame_index <= frame_index
        {
            // Bound GIF compositing work per worker turn so a far scrub target
            // cannot monopolize the preview worker while the pointer moves.
            *deferred_command = Some(PreviewCommand::AnimatedScrub(task));
            return;
        }
    }

    let Some(snapshot) = session.scrub_snapshots[bucket_slot].clone() else {
        send_animated_preview_failed(&task, frame_index, animated_result, repaint);
        return;
    };
    if publish_animated_preview_snapshot(&task, &snapshot, animated_result, repaint) {
        session.last_successful_scrub_bucket = Some(bucket);
    }
}

fn decode_animated_preview_frame(
    session: &mut AnimatedPreviewSession,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) {
    let frame_index = session.next_frame_index;
    let task = &session.task;
    if !animated_preview_file_snapshot_matches(task) {
        send_animated_preview_stale(task, frame_index, animated_result, repaint);
        session.next_due = None;
        return;
    }

    if !session.source.has_more_frames() && session.source.restart().is_err() {
        send_animated_preview_failed(task, frame_index, animated_result, repaint);
        session.next_due = None;
        return;
    }

    let frame = match session.source.next_frame() {
        Ok(Some(frame)) => frame,
        Ok(None) => {
            if session.source.restart().is_err() {
                send_animated_preview_failed(task, frame_index, animated_result, repaint);
                session.next_due = None;
                return;
            }
            match session.source.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) | Err(_) => {
                    send_animated_preview_failed(task, frame_index, animated_result, repaint);
                    session.next_due = None;
                    return;
                }
            }
        }
        Err(_) => {
            send_animated_preview_failed(task, frame_index, animated_result, repaint);
            session.next_due = None;
            return;
        }
    };
    let delay_ms = frame.delay_ms;
    let resized = match img::resize_to_width(frame.image, task.target_width as u32) {
        Ok(resized) => resized,
        Err(_) => {
            send_animated_preview_failed(task, frame_index, animated_result, repaint);
            session.next_due = None;
            return;
        }
    };
    if !animated_preview_file_snapshot_matches(task) {
        send_animated_preview_stale(task, frame_index, animated_result, repaint);
        session.next_due = None;
        return;
    }

    replace_animated_preview_result(
        animated_result,
        WorkerMsg::AnimatedPreviewReady(AnimatedPreviewReady {
            session_id: task.session_id,
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            frame_index,
            delay_ms,
            scrub_bucket: None,
            abandon_ack_bucket_mask: task.abandon_bucket_mask,
            pixels: Arc::from(resized.pixels),
            width: resized.width as u16,
            height: resized.height as u16,
        }),
    );
    session.next_frame_index = frame_index.saturating_add(1);
    session.next_due = Some(Instant::now() + Duration::from_millis(delay_ms as u64));
    repaint.request_repaint();
}

fn open_static_preview_session(task: &StaticPreviewTask) -> Result<StaticPreviewSession, bool> {
    if !static_preview_file_snapshot_matches(task) {
        return Err(true);
    }
    let Some(page_map) = try_load_existing_viewer_page_map_for_spad(task.path.as_ref()) else {
        return Err(false);
    };
    if page_map.page_count() == 0 || page_map.page_count() != task.page_count {
        return Err(false);
    }
    let reader = open_book_reader(task.path.as_ref()).map_err(|_| false)?;
    Ok(StaticPreviewSession {
        task: task.clone(),
        reader,
    })
}

fn static_preview_session_matches(
    session: &StaticPreviewSession,
    task: &StaticPreviewTask,
) -> bool {
    session.task.session_id == task.session_id
        && session.task.book_id == task.book_id
        && session.task.path.as_ref() == task.path.as_ref()
        && session.task.target_width == task.target_width
        && session.task.expected_size == task.expected_size
        && session.task.expected_modified == task.expected_modified
        && session.task.page_count == task.page_count
}

fn decode_static_preview_page(
    session: &mut StaticPreviewSession,
    task: &StaticPreviewTask,
    preview_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) {
    if !static_preview_session_matches(session, task) {
        return;
    }
    if task.page_count == 0 || task.page_index as usize >= task.page_count {
        send_static_preview_result(task, false, preview_result, repaint);
        return;
    }
    if !static_preview_file_snapshot_matches(task) {
        send_static_preview_result(task, true, preview_result, repaint);
        return;
    }
    let raw = match session.reader.read_page_n(task.page_index) {
        Ok(raw) if raw.len() <= MAX_THUMB_RAW_BYTES => raw,
        Ok(_) | Err(_) => {
            send_static_preview_result(task, false, preview_result, repaint);
            return;
        }
    };
    let decoded =
        match img::decode_for_thumb(&raw, ImageFormatHint::Unknown, task.target_width as u32)
            .and_then(|decoded| img::resize_to_width(decoded, task.target_width as u32))
        {
            Ok(decoded) => decoded,
            Err(_) => {
                send_static_preview_result(task, false, preview_result, repaint);
                return;
            }
        };
    if !static_preview_file_snapshot_matches(task) {
        send_static_preview_result(task, true, preview_result, repaint);
        return;
    }
    replace_animated_preview_result(
        preview_result,
        WorkerMsg::StaticPreviewReady(StaticPreviewReady {
            session_id: task.session_id,
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            page_index: task.page_index,
            pixels: Arc::from(decoded.pixels),
            width: decoded.width as u16,
            height: decoded.height as u16,
        }),
    );
    repaint.request_repaint();
}

fn send_static_preview_result(
    task: &StaticPreviewTask,
    stale: bool,
    preview_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) {
    replace_animated_preview_result(
        preview_result,
        if stale {
            WorkerMsg::StaticPreviewStale(StaticPreviewFailed {
                session_id: task.session_id,
                book_id: task.book_id.clone(),
                path: Arc::clone(&task.path),
                expected_size: task.expected_size,
                expected_modified: task.expected_modified,
                page_index: task.page_index,
            })
        } else {
            WorkerMsg::StaticPreviewFailed(StaticPreviewFailed {
                session_id: task.session_id,
                book_id: task.book_id.clone(),
                path: Arc::clone(&task.path),
                expected_size: task.expected_size,
                expected_modified: task.expected_modified,
                page_index: task.page_index,
            })
        },
    );
    repaint.request_repaint();
}

fn decode_video_preview_scene(
    session: &mut VideoPreviewSession,
    scene_percent: u8,
    control: &PreviewControl,
    tx: &ThumbResultSender,
    repaint: &RepaintNotifier,
) -> bool {
    let task = VideoPreviewTask {
        session_id: session.session_id,
        book_id: session.book_id.clone(),
        path: Arc::clone(&session.path),
        target_width: session.target_width,
        expected_size: session.expected_size,
        expected_modified: session.expected_modified,
        scene_percent,
    };
    let cancel_epoch = session.cancel_epoch;
    let cancelled = || control.cancel_epoch.load(Ordering::Acquire) != cancel_epoch;
    let result =
        process_video_preview_scene(&mut session.decoder, session.duration, &task, &cancelled);
    if cancelled() {
        return true;
    }
    match result {
        Ok(ready) => {
            if !preview_task_file_snapshot_matches(&task) {
                send_video_preview_stale(&task, tx, repaint);
                return true;
            }
            let _ = tx.send(WorkerMsg::VideoPreviewReady(VideoPreviewReady {
                session_id: task.session_id,
                book_id: task.book_id,
                path: task.path,
                expected_size: task.expected_size,
                expected_modified: task.expected_modified,
                scene_percent: task.scene_percent,
                pixels: Arc::from(ready.pixels),
                width: ready.width as u16,
                height: ready.height as u16,
            }));
            repaint.request_repaint();
            false
        }
        Err(VideoFrameError::Cancelled) => true,
        Err(error) => {
            if !preview_task_file_snapshot_matches(&task) {
                send_video_preview_stale(&task, tx, repaint);
                return true;
            }
            let session_ended = matches!(
                &error,
                VideoFrameError::Permanent(_) | VideoFrameError::Limit { .. }
            );
            if session_ended {
                let failure = VideoFailureDetail::from_error(&error);
                tracing::debug!(
                    id = %task.book_id.0.to_hex(),
                    path = %task.path.display(),
                    failure = %failure.reason,
                    frames = ?failure.frames,
                    packets = ?failure.packets,
                    elapsed_ms = ?failure.elapsed.map(|value| value.as_millis()),
                    "video preview terminal failure"
                );
            }
            send_video_preview_failed(&task, session_ended, tx, repaint);
            session_ended
        }
    }
}

fn send_video_preview_failed(
    task: &VideoPreviewTask,
    session_ended: bool,
    tx: &ThumbResultSender,
    repaint: &RepaintNotifier,
) {
    let _ = tx.send(WorkerMsg::VideoPreviewFailed(VideoPreviewFailed {
        session_id: task.session_id,
        book_id: task.book_id.clone(),
        path: Arc::clone(&task.path),
        expected_size: task.expected_size,
        expected_modified: task.expected_modified,
        scene_percent: task.scene_percent,
        session_ended,
    }));
    repaint.request_repaint();
}

fn send_video_preview_stale(
    task: &VideoPreviewTask,
    tx: &ThumbResultSender,
    repaint: &RepaintNotifier,
) {
    let _ = tx.send(WorkerMsg::VideoPreviewStale(VideoPreviewFailed {
        session_id: task.session_id,
        book_id: task.book_id.clone(),
        path: Arc::clone(&task.path),
        expected_size: task.expected_size,
        expected_modified: task.expected_modified,
        scene_percent: task.scene_percent,
        session_ended: true,
    }));
    repaint.request_repaint();
}

fn send_animated_preview_failed(
    task: &AnimatedPreviewTask,
    frame_index: u64,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) {
    replace_animated_preview_result(
        animated_result,
        WorkerMsg::AnimatedPreviewFailed(AnimatedPreviewFailed {
            session_id: task.session_id,
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            frame_index,
            scrub_bucket: task.scrub_bucket,
            abandon_ack: false,
            abandon_ack_bucket_mask: task.abandon_bucket_mask,
        }),
    );
    repaint.request_repaint();
}

fn send_animated_preview_stale(
    task: &AnimatedPreviewTask,
    frame_index: u64,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) {
    replace_animated_preview_result(
        animated_result,
        WorkerMsg::AnimatedPreviewStale(AnimatedPreviewFailed {
            session_id: task.session_id,
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            frame_index,
            scrub_bucket: task.scrub_bucket,
            abandon_ack: false,
            abandon_ack_bucket_mask: task.abandon_bucket_mask,
        }),
    );
    repaint.request_repaint();
}

fn send_animated_preview_abandoned(
    task: &AnimatedPreviewTask,
    buckets: u64,
    frame_index: u64,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) {
    let mut task = task.clone();
    task.abandon_bucket_mask = buckets;
    replace_animated_preview_result(
        animated_result,
        WorkerMsg::AnimatedPreviewStale(AnimatedPreviewFailed {
            session_id: task.session_id,
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            frame_index,
            scrub_bucket: task.scrub_bucket,
            abandon_ack: true,
            abandon_ack_bucket_mask: buckets,
        }),
    );
    repaint.request_repaint();
}

fn send_animated_preview_unavailable(
    task: &AnimatedPreviewTask,
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    repaint: &RepaintNotifier,
) {
    replace_animated_preview_result(
        animated_result,
        WorkerMsg::AnimatedPreviewUnavailable(AnimatedPreviewUnavailable {
            session_id: task.session_id,
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            scrub_bucket: task.scrub_bucket,
            abandon_ack_bucket_mask: task.abandon_bucket_mask,
        }),
    );
    repaint.request_repaint();
}

fn replace_animated_preview_result(
    animated_result: &Arc<Mutex<Option<WorkerMsg>>>,
    result: WorkerMsg,
) {
    match animated_result.lock() {
        Ok(mut current) => *current = Some(result),
        Err(poisoned) => *poisoned.into_inner() = Some(result),
    }
}

fn clear_animated_preview_result(animated_result: &Arc<Mutex<Option<WorkerMsg>>>) {
    match animated_result.lock() {
        Ok(mut current) => *current = None,
        Err(poisoned) => *poisoned.into_inner() = None,
    }
}

fn preview_task_file_snapshot_matches(task: &VideoPreviewTask) -> bool {
    preview_file_snapshot_matches(&task.path, task.expected_size, task.expected_modified)
}

fn animated_preview_file_snapshot_matches(task: &AnimatedPreviewTask) -> bool {
    preview_file_snapshot_matches(&task.path, task.expected_size, task.expected_modified)
}

fn static_preview_file_snapshot_matches(task: &StaticPreviewTask) -> bool {
    preview_file_snapshot_matches(&task.path, task.expected_size, task.expected_modified)
}

fn preview_file_snapshot_matches(
    path: &Path,
    expected_size: u64,
    expected_modified: Option<SystemTime>,
) -> bool {
    let Ok(current) = FileSnapshot::read(path) else {
        return false;
    };
    if matches!(book_source_kind(path), BookSourceKind::Folder) {
        current.modified == expected_modified
    } else {
        current.size == expected_size && current.modified == expected_modified
    }
}

struct VideoWorkerContext {
    shared: Arc<WorkerShared>,
    tx: ThumbResultSender,
    repaint: RepaintNotifier,
    generation: Arc<AtomicU64>,
    thumbnail_sem: Arc<Semaphore>,
    visible_artifact_ids: Arc<Mutex<HashSet<BookId>>>,
}

struct VideoResultContext<'a> {
    task_gen: u64,
    task_artifact_generation: u64,
    shared: &'a WorkerShared,
    generation: &'a Arc<AtomicU64>,
    tx: &'a ThumbResultSender,
    repaint: &'a RepaintNotifier,
    origin: RequestOrigin,
    visible_artifact_ids: &'a Arc<Mutex<HashSet<BookId>>>,
}

fn handle_video_result(
    task: VideoThumbTask,
    result: Result<VideoWorkResult, String>,
    context: VideoResultContext<'_>,
) {
    let VideoResultContext {
        task_gen,
        task_artifact_generation,
        shared,
        generation,
        tx,
        repaint,
        origin,
        visible_artifact_ids,
    } = context;

    if task_gen != generation.load(Ordering::Relaxed)
        || task_artifact_generation != shared.artifact_generation.load(Ordering::Relaxed)
        || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
    {
        return;
    }
    let currently_visible = background_artifact_is_visible(visible_artifact_ids, &task.book_id);
    let should_notify = origin.is_visible() || currently_visible;
    match result {
        Ok(VideoWorkResult::Ready { ready, webp }) => {
            if !thumb_task_file_snapshot_matches_video(&task) {
                send_video_stale(&task, task_gen, tx, repaint, visible_artifact_ids, origin);
                return;
            }
            let revision =
                SourceRevision::from_file_state(task.expected_size, task.expected_modified);
            if should_notify {
                let _gate = shared.artifact_gate.read();
                if shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation) {
                    shared.mem_cache.put_for_revision(
                        task.book_id.clone(),
                        task.target_width,
                        Thumbnail {
                            width: ready.width,
                            height: ready.height,
                            pixels: Arc::clone(&ready.pixels),
                        },
                        revision,
                    );
                }
            }
            clear_thumbnail_failure_for_video(shared, &task);
            tracing::debug!(
                id = %task.book_id.0.to_hex(),
                path = %task.path.display(),
                "video thumb success"
            );
            send_video_ready(
                &task,
                ready,
                task_gen,
                tx,
                repaint,
                visible_artifact_ids,
                origin,
            );
            if let Some(webp) = webp {
                let deferred = DeferredCache {
                    generation: Arc::clone(generation),
                    artifact_generation: Arc::clone(&shared.artifact_generation),
                    book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
                    artifact_gate: Arc::clone(&shared.artifact_gate),
                    page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
                    task_generation: task_gen,
                    task_artifact_generation,
                    task_book_artifact_generation: task.book_artifact_generation,
                    disk_cache: Arc::clone(&shared.disk_cache),
                    id: task.book_id.clone(),
                    source_path: Arc::clone(&task.path),
                    file_size: task.expected_size,
                    modified: task.expected_modified,
                    thumb: Some(DeferredThumbWrite::new(webp)),
                    is_video_thumbnail: true,
                    page_map: None,
                };
                tokio::spawn(async move {
                    deferred.execute().await;
                });
            }
        }
        Ok(VideoWorkResult::Stale) => {
            send_video_stale(&task, task_gen, tx, repaint, visible_artifact_ids, origin)
        }
        Ok(VideoWorkResult::Failed) | Err(_) => {
            if !thumb_task_file_snapshot_matches_video(&task) {
                send_video_stale(&task, task_gen, tx, repaint, visible_artifact_ids, origin);
                return;
            }
            tracing::debug!(
                id = %task.book_id.0.to_hex(),
                path = %task.path.display(),
                "video thumbnail failed"
            );
            if should_notify {
                let _ = tx.send(WorkerMsg::FailedWithRevision {
                    book_id: task.book_id.clone(),
                    task_generation: task_gen,
                    expected_size: task.expected_size,
                    expected_modified: task.expected_modified,
                    book_artifact_generation: task.book_artifact_generation,
                    thumbnail_generation: 0,
                    request_key: None,
                });
            }
            if currently_visible {
                repaint.request_repaint();
            }
        }
        Ok(VideoWorkResult::FailedPermanent(failure)) => {
            if !thumb_task_file_snapshot_matches_video(&task) {
                send_video_stale(&task, task_gen, tx, repaint, visible_artifact_ids, origin);
                return;
            }
            if let Some(failure) = failure {
                tracing::debug!(
                    id = %task.book_id.0.to_hex(),
                    path = %task.path.display(),
                    failure = %failure.reason,
                    frames = ?failure.frames,
                    packets = ?failure.packets,
                    elapsed_ms = ?failure.elapsed.map(|value| value.as_millis()),
                    "video permanent failure"
                );
            }
            emit_video_permanent_failure(
                shared,
                &task,
                task_gen,
                tx,
                repaint,
                visible_artifact_ids,
                origin,
            );
        }
    }
}

fn lookup_video_cache(
    task: &VideoThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    task_artifact_generation: u64,
    origin: RequestOrigin,
) -> VideoWorkResult {
    if task_artifact_generation != shared.artifact_generation.load(Ordering::Relaxed)
        || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
        || !thumb_task_file_snapshot_matches_video(task)
    {
        tracing::debug!(id = %task.book_id.0.to_hex(), "video thumbnail stale before cache lookup");
        return VideoWorkResult::Stale;
    }
    let revision = SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    shared.schedule_video_artifact_prune(
        &task.book_id,
        Arc::clone(&task.path),
        revision.clone(),
        task_artifact_generation,
        task.book_artifact_generation,
    );
    let _ = shared
        .mem_cache
        .prune_revisions_except(&task.book_id, &revision);
    if let Some(thumb) =
        shared
            .mem_cache
            .get_for_revision(&task.book_id, task.target_width, &revision)
    {
        if generation.load(Ordering::Relaxed) != task_generation
            || shared.artifact_generation.load(Ordering::Relaxed) != task_artifact_generation
            || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
            || !thumb_task_file_snapshot_matches_video(task)
        {
            return VideoWorkResult::Stale;
        }
        tracing::debug!(id = %task.book_id.0.to_hex(), "video thumbnail memory hit");
        clear_thumbnail_failure_for_video(shared, task);
        return VideoWorkResult::Ready {
            ready: ReadyThumb {
                book_id: task.book_id.clone(),
                book_artifact_generation: task.book_artifact_generation,
                thumbnail_generation: 0,
                pixels: thumb.pixels,
                width: thumb.width,
                height: thumb.height,
                expected_size: task.expected_size,
                expected_modified: task.expected_modified,
                generated: false,
            },
            webp: None,
        };
    }
    if let Some(webp) =
        shared
            .disk_cache
            .get_thumb(&task.book_id, task.expected_size, task.expected_modified)
    {
        if let Ok(decoded) = img::decode_webp(&webp) {
            if generation.load(Ordering::Relaxed) != task_generation
                || shared.artifact_generation.load(Ordering::Relaxed) != task_artifact_generation
                || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
                || !thumb_task_file_snapshot_matches_video(task)
            {
                return VideoWorkResult::Stale;
            }
            let ready = ready_from_decoded(decoded, task.clone());
            if origin.is_visible() {
                shared.mem_cache.put_for_revision(
                    task.book_id.clone(),
                    task.target_width,
                    Thumbnail {
                        width: ready.width,
                        height: ready.height,
                        pixels: Arc::clone(&ready.pixels),
                    },
                    revision,
                );
            }
            tracing::debug!(id = %task.book_id.0.to_hex(), "video thumbnail disk hit");
            clear_thumbnail_failure_for_video(shared, task);
            return VideoWorkResult::Ready { ready, webp: None };
        }
        tracing::debug!(id = %task.book_id.0.to_hex(), "video thumbnail disk cache decode miss");
    }
    if shared.artifact_failure_cache.as_ref().is_some_and(|cache| {
        cache.has_failure_for_revision(&task.book_id, &revision, ArtifactKind::Thumbnail)
    }) {
        tracing::debug!(id = %task.book_id.0.to_hex(), "video thumbnail failure-cache hit");
        return VideoWorkResult::FailedPermanent(None);
    }
    tracing::debug!(id = %task.book_id.0.to_hex(), "video thumbnail cache miss");
    VideoWorkResult::Failed
}

fn send_video_ready(
    task: &VideoThumbTask,
    ready: ReadyThumb,
    task_gen: u64,
    tx: &ThumbResultSender,
    repaint: &RepaintNotifier,
    visible_artifact_ids: &Arc<Mutex<HashSet<BookId>>>,
    origin: RequestOrigin,
) {
    let currently_visible = background_artifact_is_visible(visible_artifact_ids, &task.book_id);
    if origin.is_visible() || currently_visible {
        let _ = tx.send(WorkerMsg::VideoReady(VideoReady {
            ready,
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            generation: task_gen,
        }));
    }
    if currently_visible {
        repaint.request_repaint();
    }
}

fn send_video_stale(
    task: &VideoThumbTask,
    task_gen: u64,
    tx: &ThumbResultSender,
    repaint: &RepaintNotifier,
    visible_artifact_ids: &Arc<Mutex<HashSet<BookId>>>,
    origin: RequestOrigin,
) {
    let currently_visible = background_artifact_is_visible(visible_artifact_ids, &task.book_id);
    tracing::debug!(
        id = %task.book_id.0.to_hex(),
        expected_size = task.expected_size,
        "video stale"
    );
    if origin.is_visible() || currently_visible {
        let _ = tx.send(WorkerMsg::VideoStale {
            book_id: task.book_id.clone(),
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            generation: task_gen,
        });
    }
    if currently_visible {
        repaint.request_repaint();
    }
}

fn emit_video_permanent_failure(
    shared: &WorkerShared,
    task: &VideoThumbTask,
    task_generation: u64,
    tx: &ThumbResultSender,
    repaint: &RepaintNotifier,
    visible_artifact_ids: &Arc<Mutex<HashSet<BookId>>>,
    origin: RequestOrigin,
) {
    let currently_visible = background_artifact_is_visible(visible_artifact_ids, &task.book_id);
    mark_thumbnail_failure_for_video(shared, task);
    if origin.is_visible() || currently_visible {
        let _ = tx.send(WorkerMsg::FailedPermanentWithRevision {
            book_id: task.book_id.clone(),
            task_generation,
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            book_artifact_generation: task.book_artifact_generation,
            thumbnail_generation: 0,
            request_key: None,
        });
    }
    if currently_visible {
        repaint.request_repaint();
    }
}

fn process_video_thumb(
    task: VideoThumbTask,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    shared: &WorkerShared,
    task_artifact_generation: u64,
) -> VideoWorkResult {
    if !thumb_task_file_snapshot_matches_video(&task) {
        return VideoWorkResult::Stale;
    }
    if task.expected_size == 0 {
        return VideoWorkResult::FailedPermanent(Some(VideoFailureDetail::reason(
            "video source has an empty file snapshot",
        )));
    }

    let cancelled = || {
        generation.load(Ordering::Acquire) != task_generation
            || shared.artifact_generation.load(Ordering::Acquire) != task_artifact_generation
            || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
    };
    let mut decoder = match VideoFrameSource::open(task.path.as_ref(), task.target_width, cancelled)
    {
        Ok(decoder) => decoder,
        Err(VideoFrameError::Cancelled) => return VideoWorkResult::Stale,
        Err(error) => {
            if cancelled() || !thumb_task_file_snapshot_matches_video(&task) {
                return VideoWorkResult::Stale;
            }
            return video_decode_failure(&error);
        }
    };
    if cancelled() {
        return VideoWorkResult::Stale;
    }
    let Some(duration) = decoder.duration().filter(|duration| !duration.is_zero()) else {
        return if cancelled() || !thumb_task_file_snapshot_matches_video(&task) {
            VideoWorkResult::Stale
        } else {
            VideoWorkResult::FailedPermanent(Some(VideoFailureDetail::reason(
                "video duration is unavailable or zero",
            )))
        };
    };
    let position = duration.mul_f64(VIDEO_THUMB_POSITION_RATIO);
    tracing::debug!(
        id = %task.book_id.0.to_hex(),
        path = %task.path.display(),
        position_ms = position.as_millis(),
        "video seek"
    );
    if let Err(error) = decoder.seek(position, cancelled) {
        return if cancelled() || !thumb_task_file_snapshot_matches_video(&task) {
            VideoWorkResult::Stale
        } else {
            video_decode_failure(&error)
        };
    }
    let Some(decoded) = (match decoder.decode_at(position, cancelled) {
        Ok(frame) => frame,
        Err(error) => {
            return if cancelled() || !thumb_task_file_snapshot_matches_video(&task) {
                VideoWorkResult::Stale
            } else {
                video_decode_failure(&error)
            };
        }
    }) else {
        return if cancelled() || !thumb_task_file_snapshot_matches_video(&task) {
            VideoWorkResult::Stale
        } else {
            VideoWorkResult::FailedPermanent(Some(VideoFailureDetail::reason(
                "video ended before the thumbnail position",
            )))
        };
    };
    if cancelled() || !thumb_task_file_snapshot_matches_video(&task) {
        return VideoWorkResult::Stale;
    }
    let webp = img::encode_webp(&decoded).ok();
    VideoWorkResult::Ready {
        ready: ready_from_decoded(decoded, task),
        webp,
    }
}

fn process_video_preview_scene(
    decoder: &mut VideoFrameSource,
    duration: Duration,
    task: &VideoPreviewTask,
    cancelled: &impl Fn() -> bool,
) -> Result<img::DecodedImage, VideoFrameError> {
    let position = duration.mul_f64(task.scene_percent as f64 / 100.0);
    decoder.seek(position, cancelled)?;
    decoder
        .decode_at(position, cancelled)?
        .ok_or_else(|| VideoFrameError::Permanent("video ended before the preview position".into()))
}

enum VideoWorkResult {
    Ready {
        ready: ReadyThumb,
        webp: Option<Vec<u8>>,
    },
    Stale,
    Failed,
    FailedPermanent(Option<VideoFailureDetail>),
}

struct VideoFailureDetail {
    reason: String,
    frames: Option<usize>,
    packets: Option<usize>,
    elapsed: Option<Duration>,
}

impl VideoFailureDetail {
    fn reason(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            frames: None,
            packets: None,
            elapsed: None,
        }
    }

    fn from_error(error: &VideoFrameError) -> Self {
        match error {
            VideoFrameError::Permanent(reason) => Self::reason(reason.clone()),
            VideoFrameError::Limit {
                frames,
                packets,
                elapsed,
            } => Self {
                reason: "video decode limit exceeded".into(),
                frames: Some(*frames),
                packets: Some(*packets),
                elapsed: Some(*elapsed),
            },
            VideoFrameError::Cancelled | VideoFrameError::Io(_) => Self::reason(error.to_string()),
        }
    }
}

fn video_decode_failure(error: &VideoFrameError) -> VideoWorkResult {
    match error {
        VideoFrameError::Cancelled => VideoWorkResult::Stale,
        VideoFrameError::Io(_) => VideoWorkResult::Failed,
        VideoFrameError::Permanent(_) | VideoFrameError::Limit { .. } => {
            VideoWorkResult::FailedPermanent(Some(VideoFailureDetail::from_error(error)))
        }
    }
}

fn thumb_task_file_snapshot_matches_video(task: &VideoThumbTask) -> bool {
    let Ok(current) = FileSnapshot::read(&task.path) else {
        return false;
    };
    current.size == task.expected_size && current.modified == task.expected_modified
}

fn failed_thumb_msg(id: BookId, path: &Path, err: &anyhow::Error) -> WorkerMsg {
    if is_permanent_thumb_error(Some(path), None, err) {
        WorkerMsg::FailedPermanent(id)
    } else {
        WorkerMsg::Failed(id)
    }
}

fn failed_thumb_msg_for_image_decode(id: BookId, raw: &[u8], err: &anyhow::Error) -> WorkerMsg {
    let fmt = ImageFormatHint::from_magic(raw);
    if is_permanent_thumb_error(None, Some(fmt), err) {
        WorkerMsg::FailedPermanent(id)
    } else {
        WorkerMsg::Failed(id)
    }
}

fn is_permanent_thumb_error(
    _path: Option<&Path>,
    image_format: Option<ImageFormatHint>,
    err: &anyhow::Error,
) -> bool {
    #[cfg(feature = "avif")]
    let _ = image_format;
    let err_text = format!("{err:#}").to_ascii_lowercase();

    // rar feature 無効時だけ RAR/CBR を恒久失敗にする。feature 有効時は一時失敗として扱う。
    #[cfg(not(feature = "rar"))]
    if _path
        .map(|path| matches!(book_source_kind(path), BookSourceKind::Rar))
        .unwrap_or(false)
        || err_text.contains("rar サポートが無効")
        || err_text.contains("rar support is disabled")
    {
        return true;
    }

    #[cfg(not(feature = "sevenz"))]
    if _path
        .map(|path| matches!(book_source_kind(path), BookSourceKind::SevenZ))
        .unwrap_or(false)
        || err_text.contains("7z support is disabled")
    {
        return true;
    }

    // avif feature 無効時だけ AVIF を恒久失敗にする。feature 有効時は通常の decode error として扱う。
    #[cfg(not(feature = "avif"))]
    if matches!(image_format, Some(ImageFormatHint::Avif))
        || err_text.contains("format avif is not supported")
        || err_text.contains("avif is not supported")
    {
        return true;
    }

    // 形式や内容として確定的に失敗しているものは恒久失敗として扱う。
    err_text.contains("アーカイブに画像がありません")
        || err_text.contains("no image in archive")
        || err_text.contains("corrupt deflate stream")
        || err_text.contains("invalid zip archive")
        || err_text.contains("unsupported archive")
        || err_text.contains("epub encrypted/drm package is not supported")
        || err_text.contains("meta-inf/encryption.xml found")
        || err_text.contains("unsupported image format")
        || (err_text.contains("the image format") && err_text.contains("is not supported"))
}

fn thumb_task_file_snapshot_matches(task: &ThumbTask) -> bool {
    let Ok(current) = FileSnapshot::read(&task.path) else {
        return false;
    };
    if matches!(book_source_kind(&task.path), BookSourceKind::Folder) {
        current.modified == task.expected_modified
    } else {
        current.size == task.expected_size && current.modified == task.expected_modified
    }
}

// ── 共有状態 ──────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThumbnailLane {
    Image,
    Video,
}

/// Global permit acquisition and completion-credit state for the two existing thumbnail lanes.
/// `start_pending` is a one-shot starvation guard, not a reserved slot.
#[derive(Default)]
struct ThumbnailLaneState {
    progress: Mutex<LaneProgressState>,
    wake: Notify,
}

#[derive(Default)]
struct LaneProgressState {
    image: LaneProgress,
    video: LaneProgress,
    base_goal: usize,
    global_goal: usize,
    start_pending: Option<ThumbnailLane>,
    image_completion_credit: usize,
    video_completion_credit: usize,
}

#[derive(Default)]
struct LaneProgress {
    /// Requests accepted by the public lane API until the lane worker retires them.
    pending_requests: usize,
    waiting: usize,
    running: usize,
}

impl ThumbnailLaneState {
    fn new(base_goal: usize) -> Self {
        Self {
            progress: Mutex::new(LaneProgressState {
                base_goal,
                global_goal: base_goal,
                ..LaneProgressState::default()
            }),
            wake: Notify::new(),
        }
    }

    fn update_global_goal(&self, path: &Path, medium: StorageMedium) {
        let medium_name = match medium {
            StorageMedium::Hdd => "hdd",
            StorageMedium::Ssd => "ssd",
            StorageMedium::Unknown => "unknown",
        };
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let base_goal = state.base_goal;
        let global_goal = match medium {
            StorageMedium::Hdd => base_goal.min(2),
            StorageMedium::Ssd | StorageMedium::Unknown => base_goal,
        }
        .max(1);
        if state.global_goal == global_goal {
            return;
        }
        state.global_goal = global_goal;
        tracing::info!(
            path = %path.display(),
            medium = medium_name,
            base_goal,
            global_goal,
            "thumbnail global goal updated"
        );
        drop(state);
        self.wake.notify_waiters();
    }

    fn progress(state: &LaneProgressState, lane: ThumbnailLane) -> &LaneProgress {
        match lane {
            ThumbnailLane::Image => &state.image,
            ThumbnailLane::Video => &state.video,
        }
    }

    fn progress_mut(state: &mut LaneProgressState, lane: ThumbnailLane) -> &mut LaneProgress {
        match lane {
            ThumbnailLane::Image => &mut state.image,
            ThumbnailLane::Video => &mut state.video,
        }
    }

    fn other_lane(lane: ThumbnailLane) -> ThumbnailLane {
        match lane {
            ThumbnailLane::Image => ThumbnailLane::Video,
            ThumbnailLane::Video => ThumbnailLane::Image,
        }
    }

    fn completion_credit(state: &LaneProgressState, lane: ThumbnailLane) -> usize {
        match lane {
            ThumbnailLane::Image => state.image_completion_credit,
            ThumbnailLane::Video => state.video_completion_credit,
        }
    }

    fn completion_credit_mut(state: &mut LaneProgressState, lane: ThumbnailLane) -> &mut usize {
        match lane {
            ThumbnailLane::Image => &mut state.image_completion_credit,
            ThumbnailLane::Video => &mut state.video_completion_credit,
        }
    }

    fn clear_completion_credit_at_empty_boundary(
        state: &mut LaneProgressState,
        lane: ThumbnailLane,
    ) {
        let progress = Self::progress(state, lane);
        if progress.pending_requests == 0 && progress.waiting == 0 && progress.running == 0 {
            *Self::completion_credit_mut(state, lane) = 0;
        }
    }

    fn refresh_start_pending(state: &mut LaneProgressState) {
        if state.start_pending.is_some_and(|lane| {
            Self::progress(state, lane).waiting == 0
                || Self::progress(state, Self::other_lane(lane)).running == 0
        }) {
            state.start_pending = None;
        }
        if state.start_pending.is_none() {
            for lane in [ThumbnailLane::Image, ThumbnailLane::Video] {
                let progress = Self::progress(state, lane);
                if progress.waiting > 0
                    && progress.running == 0
                    && Self::progress(state, Self::other_lane(lane)).running > 0
                {
                    state.start_pending = Some(lane);
                    break;
                }
            }
        }
    }

    fn mark_waiting(&self, lane: ThumbnailLane, _origin: RequestOrigin) {
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Self::progress_mut(&mut state, lane).waiting += 1;
        Self::refresh_start_pending(&mut state);
    }

    fn mark_request_pending(&self, lane: ThumbnailLane, _origin: RequestOrigin) {
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Self::progress_mut(&mut state, lane).pending_requests += 1;
    }

    fn retire_request_pending(&self, lane: ThumbnailLane, _origin: RequestOrigin) {
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Self::progress_mut(&mut state, lane).pending_requests -= 1;
        Self::clear_completion_credit_at_empty_boundary(&mut state, lane);
        Self::refresh_start_pending(&mut state);
        self.wake.notify_waiters();
    }

    fn cancel_waiting(&self, lane: ThumbnailLane, _origin: RequestOrigin) {
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Self::progress_mut(&mut state, lane).waiting -= 1;
        Self::clear_completion_credit_at_empty_boundary(&mut state, lane);
        Self::refresh_start_pending(&mut state);
        self.wake.notify_waiters();
    }

    fn may_start(&self, lane: ThumbnailLane) -> bool {
        let state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if Self::running_total(&state) >= state.global_goal {
            return false;
        }
        if let Some(start_pending) = state.start_pending {
            // Existing cross-lane starvation rescue has priority over completion credits.
            return start_pending == lane;
        }
        let image_credit = Self::completion_credit(&state, ThumbnailLane::Image);
        let video_credit = Self::completion_credit(&state, ThumbnailLane::Video);
        (image_credit == 0 && video_credit == 0) || Self::completion_credit(&state, lane) > 0
    }

    fn running_total(state: &LaneProgressState) -> usize {
        state.image.running + state.video.running
    }

    fn try_started(
        self: &Arc<Self>,
        lane: ThumbnailLane,
        origin: RequestOrigin,
    ) -> Option<LaneRunningGuard> {
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if Self::running_total(&state) >= state.global_goal {
            return None;
        }
        {
            let progress = Self::progress_mut(&mut state, lane);
            progress.waiting -= 1;
            progress.running += 1;
        }
        if state.start_pending == Some(lane) {
            state.start_pending = None;
        }
        if Self::completion_credit(&state, lane) > 0 {
            // A successful acquire consumes exactly one credit for its lane.
            *Self::completion_credit_mut(&mut state, lane) -= 1;
        }
        Self::clear_completion_credit_at_empty_boundary(&mut state, lane);
        Self::refresh_start_pending(&mut state);
        self.wake.notify_waiters();
        Some(LaneRunningGuard {
            lanes: Arc::clone(self),
            lane,
            origin,
        })
    }

    fn finished(&self, lane: ThumbnailLane, _origin: RequestOrigin) {
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Self::progress_mut(&mut state, lane).running -= 1;
        if Self::progress(&state, lane).pending_requests > 0 {
            // Preserve every completion credit while this lane still has accepted requests in its backlog.
            *Self::completion_credit_mut(&mut state, lane) += 1;
        }
        Self::clear_completion_credit_at_empty_boundary(&mut state, lane);
        Self::refresh_start_pending(&mut state);
        self.wake.notify_waiters();
    }

    fn reset_transient(&self) {
        let mut state = self
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.start_pending = None;
        state.image_completion_credit = 0;
        state.video_completion_credit = 0;
        self.wake.notify_waiters();
    }
}

struct PendingRequestGuard {
    lanes: Arc<ThumbnailLaneState>,
    lane: ThumbnailLane,
    origin: RequestOrigin,
}

impl PendingRequestGuard {
    fn new(lanes: Arc<ThumbnailLaneState>, lane: ThumbnailLane, origin: RequestOrigin) -> Self {
        Self {
            lanes,
            lane,
            origin,
        }
    }
}

impl Drop for PendingRequestGuard {
    fn drop(&mut self) {
        self.lanes.retire_request_pending(self.lane, self.origin);
    }
}

async fn acquire_thumbnail_permit(
    semaphore: Arc<Semaphore>,
    lanes: Arc<ThumbnailLaneState>,
    lane: ThumbnailLane,
    display_mailbox: Option<Arc<DisplayThumbMailbox>>,
    display_only: bool,
    origin: RequestOrigin,
) -> Option<(tokio::sync::OwnedSemaphorePermit, LaneRunningGuard)> {
    lanes.mark_waiting(lane, origin);
    loop {
        let notified = lanes.wake.notified();
        if let Some(display_mailbox) = display_mailbox.as_ref() {
            let display_notified = display_mailbox.wake.notified();
            let has_display_work = display_mailbox.has_pending();
            if display_only && !has_display_work {
                lanes.cancel_waiting(lane, origin);
                return None;
            }
            if !display_only && has_display_work {
                display_notified.await;
                continue;
            }
            if lanes.may_start(lane) {
                match Arc::clone(&semaphore).try_acquire_owned() {
                    Ok(permit) => {
                        if let Some(running) = lanes.try_started(lane, origin) {
                            return Some((permit, running));
                        }
                        drop(permit);
                    }
                    Err(tokio::sync::TryAcquireError::Closed) => {
                        lanes.cancel_waiting(lane, origin);
                        return None;
                    }
                    Err(tokio::sync::TryAcquireError::NoPermits) => {}
                }
            }
            tokio::select! {
                _ = notified => {}
                _ = display_notified => {}
            }
            continue;
        }
        if lanes.may_start(lane) {
            match Arc::clone(&semaphore).try_acquire_owned() {
                Ok(permit) => {
                    if let Some(running) = lanes.try_started(lane, origin) {
                        return Some((permit, running));
                    }
                    drop(permit);
                }
                Err(tokio::sync::TryAcquireError::Closed) => {
                    lanes.cancel_waiting(lane, origin);
                    return None;
                }
                Err(tokio::sync::TryAcquireError::NoPermits) => {}
            }
        }
        notified.await;
    }
}

struct LaneRunningGuard {
    lanes: Arc<ThumbnailLaneState>,
    lane: ThumbnailLane,
    origin: RequestOrigin,
}

impl Drop for LaneRunningGuard {
    fn drop(&mut self) {
        self.lanes.finished(self.lane, self.origin);
    }
}

struct WorkerShared {
    mem_cache: Arc<ThumbMemCache>,
    disk_cache: Arc<DiskCache>, // バックグラウンド書き込みと共有する。
    page_map_cache: Option<Arc<PageMapDiskCache>>,
    artifact_failure_cache: Option<Arc<ArtifactFailureDiskCache>>,
    page_map_coordinator: Arc<PageMapCoordinator>,
    artifact_generation: Arc<AtomicU64>,
    book_artifact_generations: BookArtifactGenerations,
    thumbnail_generations: ThumbnailGenerations,
    artifact_gate: Arc<RwLock<()>>,
    lanes: Arc<ThumbnailLaneState>,
    next_flight_id: AtomicU64,
    in_flight: Arc<Mutex<HashSet<(ThumbTaskKey, u64)>>>,
    video_in_flight: Arc<Mutex<HashSet<(VideoThumbTaskKey, u64)>>>,
    pruned_revisions: Arc<Mutex<HashSet<ArtifactPruneKey>>>,
    req_tx: tokio::sync::mpsc::UnboundedSender<WorkerReq>,
}

impl WorkerShared {
    fn is_book_artifact_current(&self, id: &BookId, expected: u64) -> bool {
        current_book_artifact_generation(&self.book_artifact_generations, id) == expected
    }

    fn is_thumbnail_current(&self, id: &BookId, expected: u64) -> bool {
        current_thumbnail_generation(&self.thumbnail_generations, id) == expected
    }

    fn begin_task(&self, task: &ThumbTask, task_generation: u64) -> Option<TaskFlightGuard> {
        let key = ThumbTaskKey::from_task(task, task_generation);
        let mut guard = self.in_flight.lock().unwrap_or_else(|error| {
            tracing::error!("thumb worker in-flight mutex poisoned; recovering state");
            error.into_inner()
        });
        if guard.iter().any(|(existing, _)| existing == &key) {
            return None;
        }
        let flight_id = self.next_flight_id.fetch_add(1, Ordering::Relaxed);
        guard.insert((key.clone(), flight_id));
        Some(TaskFlightGuard::new(
            Arc::clone(&self.in_flight),
            (key, flight_id),
        ))
    }

    fn begin_video_task(&self, task: &VideoThumbTask) -> Option<VideoTaskFlightGuard> {
        let key = VideoThumbTaskKey::from_task(task);
        let mut guard = match self.video_in_flight.lock() {
            Ok(guard) => guard,
            Err(_) => {
                tracing::error!("thumb worker video in-flight mutex poisoned");
                return None;
            }
        };
        if guard.iter().any(|(existing, _)| existing == &key) {
            return None;
        }
        let flight_id = self.next_flight_id.fetch_add(1, Ordering::Relaxed);
        guard.insert((key.clone(), flight_id));
        Some(VideoTaskFlightGuard::new(
            Arc::clone(&self.video_in_flight),
            (key, flight_id),
        ))
    }

    fn clear_video_in_flight(&self) {
        if let Ok(mut guard) = self.video_in_flight.lock() {
            guard.clear();
        }
    }

    fn remove_video_in_flight_by_book_id(&self, id: &BookId) {
        if let Ok(mut guard) = self.video_in_flight.lock() {
            guard.retain(|(key, _)| &key.book_id != id);
        }
    }

    fn schedule_artifact_prune(
        &self,
        id: &BookId,
        source_path: Arc<Path>,
        source_revision: SourceRevision,
        task_artifact_generation: u64,
        task_book_artifact_generation: u64,
    ) {
        let key = ArtifactPruneKey {
            book_id: id.clone(),
            source_revision: source_revision.clone(),
            artifact_generation: task_artifact_generation,
            book_artifact_generation: task_book_artifact_generation,
        };
        let mut guard = match self.pruned_revisions.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        if !guard.insert(key.clone()) {
            return;
        }
        if self
            .req_tx
            .send(WorkerReq::PruneObsoleteArtifacts {
                id: id.clone(),
                source_path,
                source_revision,
                task_artifact_generation,
                task_book_artifact_generation,
            })
            .is_err()
        {
            guard.remove(&key);
        }
    }

    fn schedule_video_artifact_prune(
        &self,
        id: &BookId,
        source_path: Arc<Path>,
        source_revision: SourceRevision,
        task_artifact_generation: u64,
        task_book_artifact_generation: u64,
    ) {
        let key = ArtifactPruneKey {
            book_id: id.clone(),
            source_revision: source_revision.clone(),
            artifact_generation: task_artifact_generation,
            book_artifact_generation: task_book_artifact_generation,
        };
        let mut guard = match self.pruned_revisions.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        if !guard.insert(key.clone()) {
            return;
        }
        if self
            .req_tx
            .send(WorkerReq::PruneVideoObsoleteArtifacts {
                id: id.clone(),
                source_path,
                source_revision,
                task_artifact_generation,
                task_book_artifact_generation,
            })
            .is_err()
        {
            guard.remove(&key);
        }
    }

    fn remove_pruned_revisions_by_artifact_generation(&self, retired_generation: u64) {
        if let Ok(mut guard) = self.pruned_revisions.lock() {
            guard.retain(|key| key.artifact_generation != retired_generation);
        }
    }

    fn remove_pruned_revisions_by_book_id(&self, id: &BookId, retired_generation: Option<u64>) {
        let Some(retired_generation) = retired_generation else {
            return;
        };
        if let Ok(mut guard) = self.pruned_revisions.lock() {
            guard.retain(|key| {
                &key.book_id != id || key.book_artifact_generation != retired_generation
            });
        }
    }

    fn retry_pruned_revision(&self, key: &ArtifactPruneKey) {
        if let Ok(mut guard) = self.pruned_revisions.lock() {
            guard.remove(key);
        }
    }

    fn is_pruned_revision_current(&self, key: &ArtifactPruneKey) -> bool {
        key.artifact_generation == self.artifact_generation.load(Ordering::Relaxed)
            && self.is_book_artifact_current(&key.book_id, key.book_artifact_generation)
    }

    fn prune_obsolete_artifacts(
        &self,
        id: &BookId,
        source_path: &Path,
        source_revision: &SourceRevision,
        task_artifact_generation: u64,
        task_book_artifact_generation: u64,
    ) -> bool {
        if task_artifact_generation != self.artifact_generation.load(Ordering::Relaxed)
            || !self.is_book_artifact_current(id, task_book_artifact_generation)
        {
            return false;
        }
        let is_folder_book = matches!(book_source_kind(source_path), BookSourceKind::Folder);
        let Ok(snapshot) = FileSnapshot::read(source_path) else {
            return false;
        };
        let snapshot_size = if is_folder_book { 0 } else { snapshot.size };
        if SourceRevision::from_file_state(snapshot_size, snapshot.modified) != *source_revision {
            return false;
        }

        let thumb_candidates =
            self.disk_cache
                .obsolete_thumb_candidates(id, snapshot_size, snapshot.modified);
        let page_map_candidates = self
            .page_map_cache
            .as_ref()
            .map(|cache| cache.obsolete_page_map_candidates(id, source_revision));
        let failure_candidates = self
            .artifact_failure_cache
            .as_ref()
            .map(|cache| cache.obsolete_failure_candidates(id, source_revision));

        let _gate = self.artifact_gate.write();
        if task_artifact_generation != self.artifact_generation.load(Ordering::Relaxed)
            || !self.is_book_artifact_current(id, task_book_artifact_generation)
        {
            return false;
        }
        let Ok(snapshot) = FileSnapshot::read(source_path) else {
            return false;
        };
        let snapshot_size = if is_folder_book { 0 } else { snapshot.size };
        if SourceRevision::from_file_state(snapshot_size, snapshot.modified) != *source_revision {
            return false;
        }

        let thumbs = thumb_candidates.and_then(|candidates| {
            self.disk_cache.remove_obsolete_thumb_candidates(
                id,
                snapshot_size,
                snapshot.modified,
                &candidates,
            )
        });
        let page_maps = self.page_map_cache.as_ref().map(|cache| {
            page_map_candidates
                .unwrap_or_else(|| Ok(Vec::new()))
                .and_then(|candidates| {
                    cache.remove_obsolete_page_map_candidates(id, source_revision, &candidates)
                })
        });
        let failures = self.artifact_failure_cache.as_ref().map(|cache| {
            failure_candidates
                .unwrap_or_else(|| Ok(Vec::new()))
                .and_then(|candidates| {
                    cache.remove_obsolete_failure_candidates(id, source_revision, &candidates)
                })
        });

        let thumb_result = log_prune_result("thumbnail", id, thumbs);
        let page_map_result = page_maps
            .map(|result| log_prune_result("page-map", id, result))
            .unwrap_or(Ok(0));
        let failure_result = failures
            .map(|result| log_prune_result("artifact failure", id, result))
            .unwrap_or(Ok(0));
        let removed = thumb_result.as_ref().copied().unwrap_or(0)
            + page_map_result.as_ref().copied().unwrap_or(0)
            + failure_result.as_ref().copied().unwrap_or(0);
        if removed > 0 {
            tracing::debug!(
                id = %id.0.to_hex(),
                thumb_removed = thumb_result.as_ref().copied().unwrap_or(0),
                page_map_removed = page_map_result.as_ref().copied().unwrap_or(0),
                failure_removed = failure_result.as_ref().copied().unwrap_or(0),
                "obsolete artifact revisions pruned"
            );
        }
        thumb_result.is_ok() && page_map_result.is_ok() && failure_result.is_ok()
    }

    fn prune_video_obsolete_artifacts(
        &self,
        id: &BookId,
        source_path: &Path,
        source_revision: &SourceRevision,
        task_artifact_generation: u64,
        task_book_artifact_generation: u64,
    ) -> bool {
        if task_artifact_generation != self.artifact_generation.load(Ordering::Relaxed)
            || !self.is_book_artifact_current(id, task_book_artifact_generation)
        {
            return false;
        }
        let Ok(snapshot) = FileSnapshot::read(source_path) else {
            return false;
        };
        if SourceRevision::from_file_state(snapshot.size, snapshot.modified) != *source_revision {
            return false;
        }

        let thumb_candidates =
            self.disk_cache
                .obsolete_thumb_candidates(id, snapshot.size, snapshot.modified);
        let failure_candidates = self
            .artifact_failure_cache
            .as_ref()
            .map(|cache| cache.obsolete_failure_candidates(id, source_revision));

        let _gate = self.artifact_gate.write();
        if task_artifact_generation != self.artifact_generation.load(Ordering::Relaxed)
            || !self.is_book_artifact_current(id, task_book_artifact_generation)
        {
            return false;
        }
        let Ok(snapshot) = FileSnapshot::read(source_path) else {
            return false;
        };
        if SourceRevision::from_file_state(snapshot.size, snapshot.modified) != *source_revision {
            return false;
        }

        let thumbs = thumb_candidates.and_then(|candidates| {
            self.disk_cache.remove_obsolete_thumb_candidates(
                id,
                snapshot.size,
                snapshot.modified,
                &candidates,
            )
        });
        let failures = self.artifact_failure_cache.as_ref().map(|cache| {
            failure_candidates
                .unwrap_or_else(|| Ok(Vec::new()))
                .and_then(|candidates| {
                    cache.remove_obsolete_failure_candidates(id, source_revision, &candidates)
                })
        });
        let thumb_result = log_prune_result("video thumbnail", id, thumbs);
        let failure_result = failures
            .map(|result| log_prune_result("video artifact failure", id, result))
            .unwrap_or(Ok(0));
        if thumb_result.as_ref().copied().unwrap_or(0)
            + failure_result.as_ref().copied().unwrap_or(0)
            > 0
        {
            tracing::debug!(
                id = %id.0.to_hex(),
                thumb_removed = thumb_result.as_ref().copied().unwrap_or(0),
                failure_removed = failure_result.as_ref().copied().unwrap_or(0),
                "obsolete video artifact revisions pruned"
            );
        }
        thumb_result.is_ok() && failure_result.is_ok()
    }
}

fn log_prune_result(
    artifact: &str,
    id: &BookId,
    result: anyhow::Result<usize>,
) -> anyhow::Result<usize> {
    match result {
        Ok(removed) => Ok(removed),
        Err(error) => {
            tracing::debug!(
                id = %id.0.to_hex(),
                artifact,
                error = %error,
                "obsolete artifact revision prune failed"
            );
            Err(error)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbTaskKey {
    pub(crate) book_id: BookId,
    pub(crate) path: Arc<Path>,
    pub(crate) cover_setting: CoverSetting,
    pub(crate) target_width: u16,
    pub(crate) expected_size: u64,
    pub(crate) expected_modified: Option<SystemTime>,
    pub(crate) bypass_cache: bool,
    pub(crate) task_generation: u64,
    pub(crate) book_artifact_generation: u64,
    pub(crate) thumbnail_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct VideoThumbTaskKey {
    book_id: BookId,
    target_width: u16,
    expected_size: u64,
    expected_modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ArtifactPruneKey {
    book_id: BookId,
    source_revision: SourceRevision,
    artifact_generation: u64,
    book_artifact_generation: u64,
}

impl ThumbTaskKey {
    fn from_task(task: &ThumbTask, task_generation: u64) -> Self {
        Self {
            book_id: task.book_id.clone(),
            path: Arc::clone(&task.path),
            cover_setting: task.cover_setting,
            target_width: task.target_width,
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            bypass_cache: task.bypass_cache,
            task_generation,
            book_artifact_generation: task.book_artifact_generation,
            thumbnail_generation: task.thumbnail_generation,
        }
    }
}

impl VideoThumbTaskKey {
    fn from_task(task: &VideoThumbTask) -> Self {
        Self {
            book_id: task.book_id.clone(),
            target_width: task.target_width,
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
        }
    }
}

struct TaskFlightGuard {
    in_flight: Arc<Mutex<HashSet<(ThumbTaskKey, u64)>>>,
    key: Option<(ThumbTaskKey, u64)>,
}

impl TaskFlightGuard {
    fn new(in_flight: Arc<Mutex<HashSet<(ThumbTaskKey, u64)>>>, key: (ThumbTaskKey, u64)) -> Self {
        Self {
            in_flight,
            key: Some(key),
        }
    }
}

impl Drop for TaskFlightGuard {
    fn drop(&mut self) {
        let Some(key) = self.key.take() else {
            return;
        };
        if let Ok(mut guard) = self.in_flight.lock() {
            guard.remove(&key);
        }
    }
}

struct VideoTaskFlightGuard {
    in_flight: Arc<Mutex<HashSet<(VideoThumbTaskKey, u64)>>>,
    key: Option<(VideoThumbTaskKey, u64)>,
}

impl VideoTaskFlightGuard {
    fn new(
        in_flight: Arc<Mutex<HashSet<(VideoThumbTaskKey, u64)>>>,
        key: (VideoThumbTaskKey, u64),
    ) -> Self {
        Self {
            in_flight,
            key: Some(key),
        }
    }
}

impl Drop for VideoTaskFlightGuard {
    fn drop(&mut self) {
        let Some(key) = self.key.take() else {
            return;
        };
        if let Ok(mut guard) = self.in_flight.lock() {
            guard.remove(&key);
        }
    }
}

struct ZipThumbnailLaneResult {
    compression: crate::infra::archive::zip::ZipCompressionMethod,
    compressed_size: u64,
    uncompressed_size: u64,
    decoded: img::DecodedImage,
    elapsed: Duration,
}

struct EpubThumbnailLaneResult {
    decoded: img::DecodedImage,
    elapsed: Duration,
}

struct FolderThumbnailLaneResult {
    decoded: img::DecodedImage,
    elapsed: Duration,
}

enum CoverThumbnailSource {
    Page(bytes::Bytes),
    Spread {
        left: bytes::Bytes,
        right: bytes::Bytes,
    },
}

fn read_cover_thumbnail_source(
    reader: &dyn BookReader,
    setting: CoverSetting,
) -> anyhow::Result<CoverThumbnailSource> {
    let page_count = reader.page_count();
    let default_page = || reader.read_first_image().map(CoverThumbnailSource::Page);

    match setting {
        CoverSetting::Default => default_page(),
        CoverSetting::Page(page) if page < page_count => reader
            .read_page_n(page)
            .map(CoverThumbnailSource::Page)
            .or_else(|_| default_page()),
        CoverSetting::Spread { left, right }
            if left < page_count && right < page_count && left != right =>
        {
            match (reader.read_page_n(left), reader.read_page_n(right)) {
                (Ok(left), Ok(right)) => Ok(CoverThumbnailSource::Spread { left, right }),
                _ => default_page(),
            }
        }
        CoverSetting::Page(_) | CoverSetting::Spread { .. } => default_page(),
    }
}

fn decode_cover_thumbnail_page(raw: &[u8], target_width: u32) -> anyhow::Result<img::DecodedImage> {
    if raw.len() > MAX_THUMB_RAW_BYTES {
        anyhow::bail!("cover page raw image exceeds thumbnail byte limit");
    }
    let decoded = img::decode_for_thumb(raw, ImageFormatHint::Unknown, target_width)?;
    img::resize_to_width(decoded, target_width)
}

fn decode_book_cover_thumbnail(
    reader: &dyn BookReader,
    setting: CoverSetting,
    target_width: u32,
) -> anyhow::Result<img::DecodedImage> {
    match read_cover_thumbnail_source(reader, setting)? {
        CoverThumbnailSource::Page(raw) => decode_cover_thumbnail_page(&raw, target_width),
        CoverThumbnailSource::Spread { left, right } => {
            let half_width = (target_width / 2).max(1);
            let left = decode_cover_thumbnail_page(&left, half_width)?;
            let right = decode_cover_thumbnail_page(&right, half_width)?;
            let width = left
                .width
                .checked_add(right.width)
                .ok_or_else(|| anyhow::anyhow!("spread cover width overflow"))?;
            let height = left.height.max(right.height);
            let pixel_count = (width as usize)
                .checked_mul(height as usize)
                .and_then(|count| count.checked_mul(4))
                .ok_or_else(|| anyhow::anyhow!("spread cover pixel count overflow"))?;
            let mut pixels = vec![255; pixel_count];
            for (image, x_offset) in [(&left, 0u32), (&right, left.width)] {
                let y_offset = (height - image.height) / 2;
                for y in 0..image.height {
                    let source_start = (y as usize * image.width as usize) * 4;
                    let destination_start =
                        ((y + y_offset) as usize * width as usize + x_offset as usize) * 4;
                    let row_bytes = image.width as usize * 4;
                    pixels[destination_start..destination_start + row_bytes]
                        .copy_from_slice(&image.pixels[source_start..source_start + row_bytes]);
                }
            }
            Ok(img::DecodedImage {
                width,
                height,
                pixels: Bgra8Pixels::from_bgra(pixels).map_err(anyhow::Error::msg)?,
            })
        }
    }
}

struct DeferredThumbWrite {
    webp: Vec<u8>,
    thumbnail_generations: Option<ThumbnailGenerations>,
    thumbnail_generation: u64,
}

impl DeferredThumbWrite {
    fn new(webp: Vec<u8>) -> Self {
        Self {
            webp,
            thumbnail_generations: None,
            thumbnail_generation: 0,
        }
    }
}

enum DeferredPageMap {
    Cached(PageMapStatus),
    Fast(PageMapFastPersistRequest),
    Ready(PageMapReadyPersistRequest),
    Complete { request: PageMapCompleteRequest },
}

// ── バックグラウンドディスクキャッシュ書き込み ────────────────────────────────

/// UI 応答を止めないための後段永続化タスク。
/// thumb の WebP 保存と Page Map 保存をまとめる。
struct DeferredCache {
    generation: Arc<AtomicU64>,
    artifact_generation: Arc<AtomicU64>,
    book_artifact_generations: BookArtifactGenerations,
    artifact_gate: Arc<RwLock<()>>,
    page_map_coordinator: Arc<PageMapCoordinator>,
    task_generation: u64,
    task_artifact_generation: u64,
    task_book_artifact_generation: u64,
    disk_cache: Arc<DiskCache>,
    id: BookId,
    source_path: Arc<Path>,
    file_size: u64,
    modified: Option<SystemTime>,
    thumb: Option<DeferredThumbWrite>,
    is_video_thumbnail: bool,
    page_map: Option<DeferredPageMap>,
}

impl DeferredCache {
    async fn execute(self) {
        let DeferredCache {
            generation,
            artifact_generation,
            book_artifact_generations,
            artifact_gate,
            page_map_coordinator,
            task_generation,
            task_artifact_generation,
            task_book_artifact_generation,
            disk_cache,
            id,
            source_path,
            file_size,
            modified,
            thumb,
            is_video_thumbnail,
            page_map,
        } = self;
        if let Some(thumb) = thumb {
            let id = id.clone();
            let disk_cache = Arc::clone(&disk_cache);
            let thumbnail_generations = thumb.thumbnail_generations;
            let thumbnail_generation = thumb.thumbnail_generation;
            let generation = Arc::clone(&generation);
            let artifact_generation = Arc::clone(&artifact_generation);
            let book_artifact_generations = Arc::clone(&book_artifact_generations);
            let artifact_gate = Arc::clone(&artifact_gate);
            let source_path = Arc::clone(&source_path);
            let is_folder_book = matches!(book_source_kind(&source_path), BookSourceKind::Folder);
            let webp = thumb.webp;
            let _ = tokio::task::spawn_blocking(move || {
                let _gate = artifact_gate.read();
                if generation.load(Ordering::Relaxed) != task_generation {
                    return;
                }
                if artifact_generation.load(Ordering::Relaxed) != task_artifact_generation {
                    return;
                }
                if current_book_artifact_generation(&book_artifact_generations, &id)
                    != task_book_artifact_generation
                {
                    return;
                }
                if thumbnail_generations.as_ref().is_some_and(|generations| {
                    current_thumbnail_generation(generations, &id) != thumbnail_generation
                }) {
                    return;
                }
                let Ok(snapshot) = FileSnapshot::read(&source_path) else {
                    tracing::debug!(
                        id = %id.0.to_hex(),
                        path = %source_path.display(),
                        "deferred cache skipped because source path disappeared"
                    );
                    return;
                };
                let snapshot_matches = if is_folder_book {
                    snapshot.modified == modified
                } else {
                    snapshot.size == file_size && snapshot.modified == modified
                };
                if !snapshot_matches {
                    tracing::debug!(
                        id = %id.0.to_hex(),
                        path = %source_path.display(),
                        expected_size = file_size,
                        actual_size = snapshot.size,
                        "deferred cache skipped because source snapshot changed"
                    );
                    return;
                }
                let write_result = disk_cache.put_thumb(&id, file_size, modified, &webp);
                match write_result {
                    Ok(()) if is_video_thumbnail => tracing::debug!(
                        id = %id.0.to_hex(),
                        "video cache persist"
                    ),
                    Ok(()) => {}
                    Err(e) => tracing::warn!("disk cache write: {e}"),
                }
            })
            .await;
        }

        if current_book_artifact_generation(&book_artifact_generations, &id)
            != task_book_artifact_generation
        {
            return;
        }
        match page_map {
            Some(DeferredPageMap::Cached(status)) => {
                page_map_coordinator.notify_page_map_cache_hit(status);
            }
            Some(DeferredPageMap::Fast(request)) => {
                page_map_coordinator.complete_fast(request).await;
            }
            Some(DeferredPageMap::Ready(request)) => {
                page_map_coordinator.complete_ready(request).await;
            }
            Some(DeferredPageMap::Complete { request }) => {
                page_map_coordinator.complete(request).await;
            }
            None => {}
        }
    }
}

// ── サムネイル生成処理 ────────────────────────────────────────────────────────

#[path = "thumb_worker/background_scheduler.rs"]
mod background_scheduler;
use background_scheduler::background_scheduler_loop;
#[path = "thumb_worker/preview_worker.rs"]
mod preview_worker;
use preview_worker::preview_worker;
#[path = "thumb_worker/video_worker.rs"]
mod video_worker;
use video_worker::video_worker_loop;
#[path = "thumb_worker/process_thumb.rs"]
mod process_thumb;

fn page_map_cache_miss_deferred(
    task: &ThumbTask,
    source_revision: &SourceRevision,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    page_map_cache: Arc<PageMapDiskCache>,
) -> Option<DeferredCache> {
    let page_map = page_map_miss_deferred_for_task(
        task,
        source_revision,
        shared,
        generation,
        task_generation,
        Arc::clone(&page_map_cache),
    )?;
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    Some(DeferredCache {
        generation: Arc::clone(generation),
        artifact_generation: Arc::clone(&shared.artifact_generation),
        book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
        artifact_gate: Arc::clone(&shared.artifact_gate),
        page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&shared.disk_cache),
        id: task.book_id.clone(),
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: None,
        is_video_thumbnail: false,
        page_map: Some(page_map),
    })
}

fn page_map_miss_deferred_for_task(
    task: &ThumbTask,
    source_revision: &SourceRevision,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    page_map_cache: Arc<PageMapDiskCache>,
) -> Option<DeferredPageMap> {
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    if task_generation != generation.load(Ordering::Relaxed)
        || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
        || !thumb_task_file_snapshot_matches(task)
    {
        return None;
    }

    #[cfg(feature = "rar")]
    if matches!(book_source_kind(&task.path), BookSourceKind::Rar) {
        let started = Instant::now();
        let output = build_book_page_map_fast_from_rar_path(&task.path);
        tracing::debug!(
            path = %task.path.display(),
            status = ?output.status,
            page_count = output.pages.len(),
            entry_index = ?output.entry_index,
            probe_bytes_received = output.probe_bytes_received,
            probe_elapsed_ms = output.elapsed.as_millis(),
            worker_elapsed_ms = started.elapsed().as_millis(),
            "rar page-map fast lane complete"
        );

        if task_generation != generation.load(Ordering::Relaxed)
            || task_artifact_generation != shared.artifact_generation.load(Ordering::Relaxed)
            || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
            || !thumb_task_file_snapshot_matches(task)
        {
            return None;
        }

        match output.status {
            RarPageMapFastStatus::Ready => {
                return Some(DeferredPageMap::Ready(PageMapReadyPersistRequest {
                    book_id: task.book_id.clone(),
                    source_path: Arc::clone(&task.path),
                    source_revision: source_revision.clone(),
                    task_generation,
                    task_artifact_generation,
                    task_book_artifact_generation: task.book_artifact_generation,
                    page_map: BookPageMap::new(source_revision.clone(), output.pages),
                    page_map_cache,
                }));
            }
            RarPageMapFastStatus::RequiresComplete(_) => {
                let request = build_page_map_complete_request(
                    task,
                    source_revision,
                    shared,
                    task_generation,
                    page_map_cache,
                );
                return shared
                    .page_map_coordinator
                    .reserve_page_map_complete_request(&request)
                    .then_some(DeferredPageMap::Complete { request });
            }
            RarPageMapFastStatus::Failed(_) => {
                shared
                    .page_map_coordinator
                    .record_page_map_terminal_failure(
                        &task.book_id,
                        source_revision,
                        task_generation,
                        task_artifact_generation,
                        task.book_artifact_generation,
                    );
                return None;
            }
        }
    }

    if matches!(book_source_kind(&task.path), BookSourceKind::SevenZ) {
        let started = Instant::now();
        let output = build_book_page_map_fast_from_sevenz_path(&task.path);
        tracing::debug!(
            path = %task.path.display(),
            status = ?output.status,
            page_count = output.pages.len(),
            entry_index = ?output.entry_index,
            probe_bytes_received = output.probe_bytes_received,
            probe_elapsed_ms = output.elapsed.as_millis(),
            worker_elapsed_ms = started.elapsed().as_millis(),
            "7z page-map fast lane complete"
        );

        if task_generation != generation.load(Ordering::Relaxed)
            || task_artifact_generation != shared.artifact_generation.load(Ordering::Relaxed)
            || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
            || !thumb_task_file_snapshot_matches(task)
        {
            return None;
        }

        match output.status {
            SevenZPageMapFastStatus::Ready => {
                return Some(DeferredPageMap::Ready(PageMapReadyPersistRequest {
                    book_id: task.book_id.clone(),
                    source_path: Arc::clone(&task.path),
                    source_revision: source_revision.clone(),
                    task_generation,
                    task_artifact_generation,
                    task_book_artifact_generation: task.book_artifact_generation,
                    page_map: BookPageMap::new(source_revision.clone(), output.pages),
                    page_map_cache,
                }));
            }
            SevenZPageMapFastStatus::RequiresComplete(reason) => {
                tracing::debug!(
                    path = %task.path.display(),
                    reason = ?reason,
                    "7z page-map fast requires complete"
                );
                let request = build_page_map_complete_request(
                    task,
                    source_revision,
                    shared,
                    task_generation,
                    page_map_cache,
                );
                return shared
                    .page_map_coordinator
                    .reserve_page_map_complete_request(&request)
                    .then_some(DeferredPageMap::Complete { request });
            }
            SevenZPageMapFastStatus::Failed(reason) => {
                tracing::debug!(
                    path = %task.path.display(),
                    reason = ?reason,
                    "7z page-map fast failed"
                );
                shared
                    .page_map_coordinator
                    .record_page_map_terminal_failure(
                        &task.book_id,
                        source_revision,
                        task_generation,
                        task_artifact_generation,
                        task.book_artifact_generation,
                    );
                return None;
            }
        }
    }

    let request = build_page_map_complete_request(
        task,
        source_revision,
        shared,
        task_generation,
        page_map_cache,
    );
    shared
        .page_map_coordinator
        .reserve_page_map_complete_request(&request)
        .then_some(DeferredPageMap::Complete { request })
}

fn page_map_cache_miss_deferred_for_task(
    task: &ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
) -> Option<DeferredCache> {
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    if task_generation != generation.load(Ordering::Relaxed)
        || task_artifact_generation != shared.artifact_generation.load(Ordering::Relaxed)
        || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
        || !thumb_task_file_snapshot_matches(task)
    {
        return None;
    }

    let source_kind = book_source_kind(&task.path);
    let is_page_map_supported_source = matches!(
        source_kind,
        BookSourceKind::Folder
            | BookSourceKind::Zip
            | BookSourceKind::Rar
            | BookSourceKind::SevenZ
            | BookSourceKind::Epub
    );
    if !is_page_map_supported_source {
        return None;
    }

    let page_map_cache = shared.page_map_cache.as_ref()?.clone();
    let source_revision =
        SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    if page_map_cache
        .get_page_count_for_revision(&task.book_id, &source_revision)
        .is_some()
    {
        return None;
    }
    if shared.artifact_failure_cache.as_ref().is_some_and(|cache| {
        cache.has_failure_for_revision(&task.book_id, &source_revision, ArtifactKind::PageMap)
    }) {
        return None;
    }

    if task_generation != generation.load(Ordering::Relaxed)
        || task_artifact_generation != shared.artifact_generation.load(Ordering::Relaxed)
        || !shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
        || !thumb_task_file_snapshot_matches(task)
    {
        return None;
    }

    shared.schedule_artifact_prune(
        &task.book_id,
        Arc::clone(&task.path),
        source_revision.clone(),
        task_artifact_generation,
        task.book_artifact_generation,
    );
    page_map_cache_miss_deferred(
        task,
        &source_revision,
        shared,
        generation,
        task_generation,
        page_map_cache,
    )
}

fn build_page_map_complete_request(
    task: &ThumbTask,
    source_revision: &SourceRevision,
    shared: &WorkerShared,
    task_generation: u64,
    page_map_cache: Arc<PageMapDiskCache>,
) -> PageMapCompleteRequest {
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    PageMapCompleteRequest {
        book_id: task.book_id.clone(),
        source_path: Arc::clone(&task.path),
        source_revision: source_revision.clone(),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        page_count: None,
        reason: None,
        page_map_cache,
    }
}

fn process_zip_thumbnail_only(
    task: ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    cache_in_memory: bool,
    _origin: RequestOrigin,
) -> (WorkerMsg, Option<DeferredCache>) {
    let book_id = task.book_id.clone();
    let zip_scan_started = Instant::now();
    let reader = match crate::infra::archive::zip::ZipReader::open(&task.path) {
        Ok(reader) => reader,
        Err(e) => {
            let msg = failed_thumb_msg(book_id.clone(), &task.path, &e);
            return (msg, None);
        }
    };
    let zip_scan_ms = zip_scan_started.elapsed();
    let thumb_started = Instant::now();

    let raw = match reader.read_page_n(0) {
        Ok(raw) => raw,
        Err(e) => {
            let msg = failed_thumb_msg(book_id.clone(), &task.path, &e);
            return (msg, None);
        }
    };
    let decoded =
        match img::decode_for_thumb(&raw, ImageFormatHint::Unknown, task.target_width as u32) {
            Ok(d) => d,
            Err(e) => {
                let msg = failed_thumb_msg_for_image_decode(book_id.clone(), &raw, &e);
                return (msg, None);
            }
        };
    let resized = match img::resize_to_width(decoded, task.target_width as u32) {
        Ok(r) => r,
        Err(e) => {
            let msg = failed_thumb_msg(book_id.clone(), &task.path, &e);
            return (msg, None);
        }
    };
    let webp = img::encode_webp(&resized).ok();

    if generation.load(Ordering::Relaxed) != task_generation {
        return (WorkerMsg::Stale(book_id.clone()), None);
    }
    if !thumb_task_file_snapshot_matches(&task) {
        return (WorkerMsg::Stale(book_id.clone()), None);
    }

    let msg = store_and_ready(resized, task.clone(), shared, cache_in_memory, true);
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    let deferred = DeferredCache {
        generation: Arc::clone(generation),
        artifact_generation: Arc::clone(&shared.artifact_generation),
        book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
        artifact_gate: Arc::clone(&shared.artifact_gate),
        page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&shared.disk_cache),
        id: book_id.clone(),
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: webp.map(DeferredThumbWrite::new),
        is_video_thumbnail: false,
        page_map: None,
    };
    let book_id_hex = book_id.0.to_hex();
    tracing::debug!(
        id = &book_id_hex[..8],
        path = %task.path.display(),
        zip_scan_ms = zip_scan_ms.as_millis(),
        thumb_ms = thumb_started.elapsed().as_millis(),
        "zip thumbnail only complete"
    );
    (msg, Some(deferred))
}

fn build_epub_thumbnail_lane(
    reader: &EpubImageReader,
    task: &ThumbTask,
    _task_generation: u64,
    _origin: RequestOrigin,
) -> anyhow::Result<EpubThumbnailLaneResult> {
    let started = Instant::now();
    let decoded =
        decode_book_cover_thumbnail(reader, task.cover_setting, task.target_width as u32)?;

    Ok(EpubThumbnailLaneResult {
        decoded,
        elapsed: started.elapsed(),
    })
}

fn process_epub_thumbnail_only(
    task: ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    cache_in_memory: bool,
    _origin: RequestOrigin,
) -> (WorkerMsg, Option<DeferredCache>) {
    let book_id = task.book_id.clone();
    let raw = match read_thumb_source_bytes(&task.path) {
        Ok(raw) => raw,
        Err(e) => {
            let msg = failed_thumb_msg(book_id.clone(), &task.path, &e);
            return (msg, None);
        }
    };

    if raw.len() > MAX_THUMB_RAW_BYTES {
        tracing::info!(
            path = %task.path.display(),
            raw_mb = raw.len() / 1_048_576,
            "thumbnail raw image too large, skipping"
        );
        return (WorkerMsg::Failed(book_id.clone()), None);
    }

    let decoded =
        match img::decode_for_thumb(&raw, ImageFormatHint::Unknown, task.target_width as u32) {
            Ok(d) => d,
            Err(e) => {
                let msg = failed_thumb_msg_for_image_decode(book_id.clone(), &raw, &e);
                return (msg, None);
            }
        };
    let resized = match img::resize_to_width(decoded, task.target_width as u32) {
        Ok(r) => r,
        Err(e) => {
            let msg = failed_thumb_msg(book_id.clone(), &task.path, &e);
            return (msg, None);
        }
    };
    let webp = img::encode_webp(&resized).ok();

    if generation.load(Ordering::Relaxed) != task_generation {
        return (WorkerMsg::Stale(book_id.clone()), None);
    }
    if !thumb_task_file_snapshot_matches(&task) {
        return (WorkerMsg::Stale(book_id.clone()), None);
    }

    let msg = store_and_ready(resized, task.clone(), shared, cache_in_memory, true);
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    let deferred = DeferredCache {
        generation: Arc::clone(generation),
        artifact_generation: Arc::clone(&shared.artifact_generation),
        book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
        artifact_gate: Arc::clone(&shared.artifact_gate),
        page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&shared.disk_cache),
        id: book_id,
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: webp.map(DeferredThumbWrite::new),
        is_video_thumbnail: false,
        page_map: None,
    };
    (msg, Some(deferred))
}

fn process_epub_book_artifacts(
    task: ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    cache_in_memory: bool,
    origin: RequestOrigin,
    page_map_cache: Arc<PageMapDiskCache>,
) -> (WorkerMsg, Option<DeferredCache>) {
    let id = task.book_id.clone();
    let source_revision =
        SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    let artifact_started = Instant::now();
    let reader = match EpubImageReader::open(&task.path) {
        Ok(reader) => reader,
        Err(e) => {
            let msg = failed_thumb_msg(id.clone(), &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "epub open: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "epub open: {e:#}");
            }
            return (msg, None);
        }
    };
    let page_count = reader.page_count();

    let (thumb_result, page_map_result) = thread::scope(|scope| {
        let thumb_handle =
            scope.spawn(|| build_epub_thumbnail_lane(&reader, &task, task_generation, origin));
        let page_map_handle = scope
            .spawn(|| build_book_page_map_fast_from_epub_reader(&reader, source_revision.clone()));

        let thumb_result = match thumb_handle.join() {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("epub thumbnail lane panicked")),
        };
        let page_map_result = match page_map_handle.join() {
            Ok(result) => result,
            Err(_) => EpubPageMapFastOutcome::RequiresComplete,
        };
        (thumb_result, page_map_result)
    });

    let EpubThumbnailLaneResult {
        decoded,
        elapsed: thumb_lane_elapsed,
    } = match thumb_result {
        Ok(result) => result,
        Err(e) => {
            let msg = failed_thumb_msg(id.clone(), &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "epub thumbnail lane: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "epub thumbnail lane: {e:#}");
            }
            return (msg, None);
        }
    };

    if generation.load(Ordering::Relaxed) != task_generation {
        return (WorkerMsg::Stale(id.clone()), None);
    }
    if !thumb_task_file_snapshot_matches(&task) {
        return (WorkerMsg::Stale(id.clone()), None);
    }

    let webp = img::encode_webp(&decoded).ok();
    let msg = store_and_ready(decoded, task.clone(), shared, cache_in_memory, true);
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    let page_map_fast_ready = matches!(page_map_result, EpubPageMapFastOutcome::Ready(_));
    let page_map = match page_map_result {
        EpubPageMapFastOutcome::Ready(page_map) => {
            Some(DeferredPageMap::Ready(PageMapReadyPersistRequest {
                book_id: task.book_id.clone(),
                source_path: Arc::clone(&task.path),
                source_revision: source_revision.clone(),
                task_generation,
                task_artifact_generation,
                task_book_artifact_generation: task.book_artifact_generation,
                page_map,
                page_map_cache: Arc::clone(&page_map_cache),
            }))
        }
        EpubPageMapFastOutcome::RequiresComplete => {
            let request = build_page_map_complete_request(
                &task,
                &source_revision,
                shared,
                task_generation,
                Arc::clone(&page_map_cache),
            );
            if shared
                .page_map_coordinator
                .reserve_page_map_complete_request(&request)
            {
                Some(DeferredPageMap::Complete { request })
            } else {
                None
            }
        }
    };

    let id_hex = id.0.to_hex();
    tracing::debug!(
        id = &id_hex[..8],
        path = %task.path.display(),
        page_count = page_count,
        page_map_fast_ready = page_map_fast_ready,
        thumb_lane_ms = thumb_lane_elapsed.as_millis(),
        artifact_total_ms = artifact_started.elapsed().as_millis(),
        "epub thumbnail/page-map lanes complete"
    );

    let deferred = DeferredCache {
        generation: Arc::clone(generation),
        artifact_generation: Arc::clone(&shared.artifact_generation),
        book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
        artifact_gate: Arc::clone(&shared.artifact_gate),
        page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&shared.disk_cache),
        id: id.clone(),
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: webp.map(DeferredThumbWrite::new),
        is_video_thumbnail: false,
        page_map,
    };
    (msg, Some(deferred))
}

fn build_zip_thumbnail_lane(
    reader: &crate::infra::archive::zip::ZipReader,
    task: &ThumbTask,
    _task_generation: u64,
    _origin: RequestOrigin,
) -> anyhow::Result<ZipThumbnailLaneResult> {
    let started = Instant::now();
    let page0_info = reader
        .page_map_image_entry_infos()
        .next()
        .ok_or_else(|| anyhow::anyhow!("no image in zip archive"))?;
    let decoded =
        decode_book_cover_thumbnail(reader, task.cover_setting, task.target_width as u32)?;

    Ok(ZipThumbnailLaneResult {
        compression: page0_info.compression,
        compressed_size: page0_info.compressed_size,
        uncompressed_size: page0_info.uncompressed_size,
        decoded,
        elapsed: started.elapsed(),
    })
}

fn process_zip_book_artifacts(
    task: ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    cache_in_memory: bool,
    origin: RequestOrigin,
    page_map_cache: Arc<PageMapDiskCache>,
) -> (WorkerMsg, Option<DeferredCache>) {
    let id = task.book_id.clone();
    let source_revision =
        SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    let artifact_started = Instant::now();
    let zip_scan_started = artifact_started;
    let reader = match crate::infra::archive::zip::ZipReader::open(&task.path) {
        Ok(reader) => reader,
        Err(e) => {
            let msg = failed_thumb_msg(id, &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "zip open: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "zip open: {e:#}");
            }
            return (msg, None);
        }
    };
    let page_count = reader.page_count();
    let zip_scan_ms = zip_scan_started.elapsed();

    let (thumb_result, page_map_result) = thread::scope(|scope| {
        let thumb_handle =
            scope.spawn(|| build_zip_thumbnail_lane(&reader, &task, task_generation, origin));
        let page_map_handle = scope.spawn(|| build_zip_page_map_fast_lanes(&reader));

        let thumb_result = match thumb_handle.join() {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("zip thumbnail lane panicked")),
        };
        let page_map_result = match page_map_handle.join() {
            Ok(result) => result,
            Err(_) => ZipPageMapFastOutput {
                status: ZipPageMapFastStatus::Failed(ZipPageMapIssueReason::ZipStructure),
                pages: Vec::new(),
                issue: None,
                compressed_bytes_seen: 0,
                uncompressed_bytes_seen: 0,
                lightweight_pages: 0,
                compressed_bytes_touched: 0,
                uncompressed_bytes_produced: 0,
                slow_fallback_pages: 0,
                slow_fallback_failed_pages: 0,
                slow_fallback_ms: Duration::default(),
                slowest_fallback_entry: None,
                elapsed: Duration::default(),
            },
        };
        (thumb_result, page_map_result)
    });

    let ZipThumbnailLaneResult {
        decoded,
        compression: thumb_compression,
        compressed_size: thumb_compressed_size,
        uncompressed_size: thumb_uncompressed_size,
        elapsed: thumb_lane_elapsed,
        ..
    } = match thumb_result {
        Ok(result) => result,
        Err(e) => {
            let msg = failed_thumb_msg(id.clone(), &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "zip thumbnail lane: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "zip thumbnail lane: {e:#}");
            }
            return (msg, None);
        }
    };

    let ZipPageMapFastOutput {
        status: fast_lane_status,
        pages: page_map_pages,
        compressed_bytes_seen: page_map_compressed_bytes_seen,
        uncompressed_bytes_seen: page_map_uncompressed_bytes_seen,
        lightweight_pages: page_map_lightweight_pages,
        compressed_bytes_touched: page_map_compressed_bytes_touched,
        uncompressed_bytes_produced: page_map_uncompressed_bytes_produced,
        slow_fallback_pages: page_map_slow_fallback_pages,
        slow_fallback_failed_pages: page_map_slow_fallback_failed_pages,
        slow_fallback_ms: page_map_slow_fallback_ms,
        slowest_fallback_entry: page_map_slowest_fallback_entry,
        issue: page_map_issue,
        elapsed: page_map_elapsed,
    } = page_map_result;

    if generation.load(Ordering::Relaxed) != task_generation {
        return (WorkerMsg::Stale(id.clone()), None);
    }

    let webp = img::encode_webp(&decoded).ok();

    let id_hex = id.0.to_hex();
    tracing::debug!(
        id = &id_hex[..8],
        path = %task.path.display(),
        page_count = page_count,
        zip_scan_ms = zip_scan_ms.as_millis(),
        thumb_lane_ms = thumb_lane_elapsed.as_millis(),
        thumb_compression = ?thumb_compression,
        thumb_compressed_size = thumb_compressed_size,
        thumb_uncompressed_size = thumb_uncompressed_size,
        page_map_lane_ms = page_map_elapsed.as_millis(),
        artifact_total_ms = artifact_started.elapsed().as_millis(),
        page_map_lane_status = ?fast_lane_status,
        page_map_pages = page_map_pages.len(),
        page_map_compressed_bytes_seen = page_map_compressed_bytes_seen,
        page_map_uncompressed_bytes_seen = page_map_uncompressed_bytes_seen,
        page_map_lightweight_pages = page_map_lightweight_pages,
        page_map_compressed_bytes_touched = page_map_compressed_bytes_touched,
        page_map_uncompressed_bytes_produced = page_map_uncompressed_bytes_produced,
        page_map_slow_fallback_pages = page_map_slow_fallback_pages,
        page_map_slow_fallback_failed_pages = page_map_slow_fallback_failed_pages,
        page_map_slow_fallback_ms = page_map_slow_fallback_ms.as_millis(),
        slowest_fallback_entry = ?page_map_slowest_fallback_entry,
        page_map_issue = ?page_map_issue,
        "zip thumbnail/page-map lanes complete"
    );

    if generation.load(Ordering::Relaxed) != task_generation {
        return (WorkerMsg::Stale(id.clone()), None);
    }
    if !thumb_task_file_snapshot_matches(&task) {
        return (WorkerMsg::Stale(id.clone()), None);
    }

    let msg = store_and_ready(decoded, task.clone(), shared, cache_in_memory, true);
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    let page_map = Some(DeferredPageMap::Fast(PageMapFastPersistRequest {
        book_id: task.book_id.clone(),
        source_path: Arc::clone(&task.path),
        source_revision: source_revision.clone(),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        page_count,
        fast_lane_status,
        fast_lane_pages: page_map_pages,
        page_map_cache,
    }));
    let deferred = DeferredCache {
        generation: Arc::clone(generation),
        artifact_generation: Arc::clone(&shared.artifact_generation),
        book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
        artifact_gate: Arc::clone(&shared.artifact_gate),
        page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&shared.disk_cache),
        id: id.clone(),
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: webp.map(DeferredThumbWrite::new),
        is_video_thumbnail: false,
        page_map,
    };
    (msg, Some(deferred))
}

fn build_folder_thumbnail_lane(
    reader: &FolderImageReader,
    task: &ThumbTask,
    _task_generation: u64,
    _origin: RequestOrigin,
) -> anyhow::Result<FolderThumbnailLaneResult> {
    let started = Instant::now();
    let Some(_page0_info) = reader.page_map_image_entry_infos().next() else {
        return Err(anyhow::anyhow!("no image in folder book"));
    };
    let decoded =
        decode_book_cover_thumbnail(reader, task.cover_setting, task.target_width as u32)?;

    Ok(FolderThumbnailLaneResult {
        decoded,
        elapsed: started.elapsed(),
    })
}

fn process_folder_thumbnail_only(
    task: ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    cache_in_memory: bool,
    _origin: RequestOrigin,
) -> (WorkerMsg, Option<DeferredCache>) {
    let book_id = task.book_id.clone();
    let raw = match read_thumb_source_bytes(&task.path) {
        Ok(raw) => raw,
        Err(e) => {
            let msg = failed_thumb_msg(book_id.clone(), &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "folder thumb source read: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "folder thumb source read: {e:#}");
            }
            return (msg, None);
        }
    };

    if raw.len() > MAX_THUMB_RAW_BYTES {
        tracing::info!(
            path    = %task.path.display(),
            raw_mb  = raw.len() / 1_048_576,
            "thumbnail raw image too large, skipping"
        );
        return (WorkerMsg::Failed(book_id.clone()), None);
    }

    let decoded =
        match img::decode_for_thumb(&raw, ImageFormatHint::Unknown, task.target_width as u32) {
            Ok(d) => d,
            Err(e) => {
                let msg = failed_thumb_msg_for_image_decode(book_id.clone(), &raw, &e);
                if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                    tracing::info!(path = %task.path.display(), "decode: {e:#}");
                } else {
                    tracing::warn!(path = %task.path.display(), "decode: {e:#}");
                }
                return (msg, None);
            }
        };

    let resized = match img::resize_to_width(decoded, task.target_width as u32) {
        Ok(r) => r,
        Err(e) => {
            let msg = failed_thumb_msg(book_id.clone(), &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "resize: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "resize: {e:#}");
            }
            return (msg, None);
        }
    };
    let webp = img::encode_webp(&resized).ok();

    if generation.load(Ordering::Relaxed) != task_generation {
        return (WorkerMsg::Stale(book_id.clone()), None);
    }
    if !thumb_task_file_snapshot_matches(&task) {
        return (WorkerMsg::Stale(book_id.clone()), None);
    }

    let msg = store_and_ready(resized, task.clone(), shared, cache_in_memory, true);
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    let deferred = DeferredCache {
        generation: Arc::clone(generation),
        artifact_generation: Arc::clone(&shared.artifact_generation),
        book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
        artifact_gate: Arc::clone(&shared.artifact_gate),
        page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&shared.disk_cache),
        id: book_id,
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: webp.map(DeferredThumbWrite::new),
        is_video_thumbnail: false,
        page_map: None,
    };
    (msg, Some(deferred))
}

fn process_folder_book_artifacts(
    task: ThumbTask,
    shared: &WorkerShared,
    generation: &Arc<AtomicU64>,
    task_generation: u64,
    cache_in_memory: bool,
    origin: RequestOrigin,
    page_map_cache: Arc<PageMapDiskCache>,
) -> (WorkerMsg, Option<DeferredCache>) {
    let id = task.book_id.clone();
    let source_revision =
        SourceRevision::from_file_state(task.expected_size, task.expected_modified);
    let artifact_started = Instant::now();
    let reader = match FolderImageReader::open(&task.path) {
        Ok(reader) => reader,
        Err(e) => {
            let msg = failed_thumb_msg(id.clone(), &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "folder open: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "folder open: {e:#}");
            }
            return (msg, None);
        }
    };

    let (thumb_result, page_map_result) = thread::scope(|scope| {
        let thumb_handle =
            scope.spawn(|| build_folder_thumbnail_lane(&reader, &task, task_generation, origin));
        let page_map_handle = scope.spawn(|| build_folder_page_map_fast_lanes(&reader));

        let thumb_result = match thumb_handle.join() {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("folder thumbnail lane panicked")),
        };
        let page_map_result = match page_map_handle.join() {
            Ok(result) => result,
            Err(_) => FolderPageMapFastLaneOutput {
                status: FolderPageMapFastStatus::Failed,
                pages: Vec::new(),
            },
        };
        (thumb_result, page_map_result)
    });

    let FolderThumbnailLaneResult {
        decoded,
        elapsed: thumb_lane_elapsed,
    } = match thumb_result {
        Ok(result) => result,
        Err(e) => {
            let msg = failed_thumb_msg(id.clone(), &task.path, &e);
            if matches!(msg, WorkerMsg::FailedPermanent(_)) {
                tracing::info!(path = %task.path.display(), "folder thumbnail lane: {e:#}");
            } else {
                tracing::warn!(path = %task.path.display(), "folder thumbnail lane: {e:#}");
            }
            return (msg, None);
        }
    };

    let FolderPageMapFastLaneOutput {
        status: fast_lane_status,
        pages: fast_lane_pages,
    } = page_map_result;

    if generation.load(Ordering::Relaxed) != task_generation {
        return (WorkerMsg::Stale(id.clone()), None);
    }
    if !thumb_task_file_snapshot_matches(&task) {
        return (WorkerMsg::Stale(id.clone()), None);
    }

    let webp = img::encode_webp(&decoded).ok();
    let msg = store_and_ready(decoded, task.clone(), shared, cache_in_memory, true);
    let task_artifact_generation = shared.artifact_generation.load(Ordering::Relaxed);
    let fast_lane_page_count = fast_lane_pages.len();

    let page_map = match fast_lane_status {
        FolderPageMapFastStatus::Ready => {
            Some(DeferredPageMap::Ready(PageMapReadyPersistRequest {
                book_id: task.book_id.clone(),
                source_path: Arc::clone(&task.path),
                source_revision: source_revision.clone(),
                task_generation,
                task_artifact_generation,
                task_book_artifact_generation: task.book_artifact_generation,
                page_map: BookPageMap::new(source_revision.clone(), fast_lane_pages),
                page_map_cache: Arc::clone(&page_map_cache),
            }))
        }
        FolderPageMapFastStatus::RequiresComplete => {
            let request = build_page_map_complete_request(
                &task,
                &source_revision,
                shared,
                task_generation,
                Arc::clone(&page_map_cache),
            );
            if shared
                .page_map_coordinator
                .reserve_page_map_complete_request(&request)
            {
                Some(DeferredPageMap::Complete { request })
            } else {
                None
            }
        }
        FolderPageMapFastStatus::Failed => {
            shared
                .page_map_coordinator
                .record_page_map_terminal_failure(
                    &task.book_id,
                    &source_revision,
                    task_generation,
                    task_artifact_generation,
                    task.book_artifact_generation,
                );
            None
        }
    };

    let id_hex = id.0.to_hex();
    tracing::debug!(
        id = &id_hex[..8],
        path = %task.path.display(),
        page_map_pages = fast_lane_page_count,
        page_map_fast_status = ?fast_lane_status,
        thumb_lane_ms = thumb_lane_elapsed.as_millis(),
        artifact_total_ms = artifact_started.elapsed().as_millis(),
        "folder thumbnail/page-map lanes complete"
    );

    let deferred = DeferredCache {
        generation: Arc::clone(generation),
        artifact_generation: Arc::clone(&shared.artifact_generation),
        book_artifact_generations: Arc::clone(&shared.book_artifact_generations),
        artifact_gate: Arc::clone(&shared.artifact_gate),
        page_map_coordinator: Arc::clone(&shared.page_map_coordinator),
        task_generation,
        task_artifact_generation,
        task_book_artifact_generation: task.book_artifact_generation,
        disk_cache: Arc::clone(&shared.disk_cache),
        id: id.clone(),
        source_path: Arc::clone(&task.path),
        file_size: task.expected_size,
        modified: task.expected_modified,
        thumb: webp.map(DeferredThumbWrite::new),
        is_video_thumbnail: false,
        page_map,
    };
    (msg, Some(deferred))
}

fn open_book_reader_for_thumb_worker(
    path: &Path,
) -> anyhow::Result<Box<dyn crate::infra::archive::BookReader>> {
    open_book_reader(path)
}

fn read_thumb_source_bytes(path: &Path) -> anyhow::Result<bytes::Bytes> {
    if is_supported_image_path(path) {
        return std::fs::read(path)
            .map(bytes::Bytes::from)
            .map_err(|e| anyhow::anyhow!("read image file: {}: {e}", path.display()));
    }

    tracing::debug!(
        path = %path.display(),
        "archive open"
    );
    let reader = open_book_reader_for_thumb_worker(path)?;
    reader.read_first_image()
}

fn store_and_ready(
    decoded: img::DecodedImage,
    task: ThumbTask,
    shared: &WorkerShared,
    cache_in_memory: bool,
    generated: bool,
) -> WorkerMsg {
    let pixels = Arc::new(decoded.pixels);
    let (w, h) = (decoded.width as u16, decoded.height as u16);

    if cache_in_memory {
        let _gate = shared.artifact_gate.read();
        if shared.is_book_artifact_current(&task.book_id, task.book_artifact_generation)
            && shared.is_thumbnail_current(&task.book_id, task.thumbnail_generation)
        {
            shared.mem_cache.put(
                task.book_id.clone(),
                task.target_width,
                Thumbnail {
                    width: w,
                    height: h,
                    pixels: Arc::clone(&pixels),
                },
            );
        }
    }

    WorkerMsg::Ready(ReadyThumb {
        book_id: task.book_id,
        book_artifact_generation: task.book_artifact_generation,
        thumbnail_generation: task.thumbnail_generation,
        pixels,
        width: w,
        height: h,
        expected_size: task.expected_size,
        expected_modified: task.expected_modified,
        generated,
    })
}

fn ready_from_decoded(decoded: img::DecodedImage, task: VideoThumbTask) -> ReadyThumb {
    let pixels = Arc::new(decoded.pixels);
    ReadyThumb {
        book_id: task.book_id,
        book_artifact_generation: task.book_artifact_generation,
        thumbnail_generation: 0,
        pixels,
        width: decoded.width as u16,
        height: decoded.height as u16,
        expected_size: task.expected_size,
        expected_modified: task.expected_modified,
        generated: false,
    }
}
