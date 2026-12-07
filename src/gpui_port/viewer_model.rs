//! GPUI adapter around the original ViewerLoader and book_settings contracts.
//! No image decode/ZIP/RAR/EPUB logic is forked here.
//!
//! Unlike a demo page viewer, this manages the complete read-session lifecycle,
//! adjacent-book navigation, the original reading direction & spread preferences,
//! stale-job rejection, animation chunks and bounded display frame ownership.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, RwLock, TryLockError, mpsc},
    time::{Duration, Instant, SystemTime},
};

use super::{
    auto_spread_plan::{
        AutoSpreadPlan, build_auto_spread_plan, display_pages_for_physical_page,
        navigation_target_page, normalize_spread_setting,
    },
    viewer_worker_manager::{
        L2StreamingStatus, ViewerWorkerManagerHandle, ViewerWorkerManagerSnapshot,
    },
    working_set::{
        Direction, DisplayRequirement, InteractiveRequestCacheKey, InteractiveRequestPlanCache,
        PageRenderSignatureKey, RenderSignature, WorkingSetAnchorPage, interactive_request_plan,
        spread_mode_tag,
    },
};
use crate::domain::viewer_policy::auto_spread_plan::effective_spread_for_page;
use crate::domain::viewer_policy::decode_layout::request_display_width_for_pair;
use crate::domain::viewer_policy::gpu_texture_limit::resolve_max_texture_side;
use crate::domain::viewer_policy::gpu_warmup::desired_gpu_warmup_sequence;
use crate::{
    domain::{
        app_settings::{ReadingDirection, ViewerQuality},
        archive::BookMeta,
        archive_settings::{
            FileSettings, SettingsStore, SpreadMode, clamp_slideshow_interval_secs,
        },
        ipc_contract::{AdjacentBook, ViewerBookState},
        page::ImageFormatHint,
        page_map::{BookPageMap, SourceRevision},
        performance::{SPAD_RAM_RATIO_MAX_PERCENT, SPAD_RAM_RATIO_MIN_PERCENT},
    },
    infra::{
        archive::{viewer_page_display_labels, viewer_page_entry_names},
        cache::viewer_bgra::{BgraCacheKey, BgraContentIdentity, BgraPageCache},
        image::decode::FrameData,
        page_map::viewer_bootstrap::{
            ViewerPageMapMode, bootstrap_viewer_page_map, bootstrap_viewer_page_map_fresh_cbz,
            try_load_existing_viewer_page_map_for_spad,
        },
        worker::viewer_loader::{
            AnimationStartMode, AnimationStreamFailure, ViewerLoadRequest, ViewerLoader,
            ViewerRequestKind, ViewerResult, ViewerResultKind,
        },
    },
    repaint::RepaintNotifier,
};
use anyhow::Result;

pub(crate) fn apply_reading_direction_order<T>(pages: &mut [T], direction: ReadingDirection) {
    if direction == ReadingDirection::RightToLeft {
        pages.reverse();
    }
}

fn book_meta_from_path(path: &Path) -> BookMeta {
    let title = if path.is_dir() {
        path.file_name()
    } else {
        path.file_stem()
    }
    .map(|n| n.to_string_lossy().into_owned())
    .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let (size, modified) = std::fs::metadata(path)
        .map(|m| {
            (
                if m.is_dir() { 0 } else { m.len() },
                m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            )
        })
        .unwrap_or((0, SystemTime::UNIX_EPOCH));
    BookMeta {
        id: crate::domain::archive::BookId::from_path(path),
        path: Arc::from(path),
        title: Arc::from(title),
        size,
        modified,
        page_count: None,
    }
}

fn book_meta_for_preview_path(path: &Path) -> Option<BookMeta> {
    let metadata = std::fs::metadata(path).ok()?;
    let title = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    Some(BookMeta {
        id: crate::domain::archive::BookId::from_path(path),
        path: Arc::from(path),
        title: Arc::from(title),
        size: if metadata.is_dir() { 0 } else { metadata.len() },
        modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        page_count: None,
    })
}

const ANIMATION_STREAM_LOW_WATERMARK: usize = 4;
const ANIMATION_STREAM_HIGH_WATERMARK: usize = 16;
const ANIMATION_RETRY_MAX_DELAY: Duration = Duration::from_millis(1_000);

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimationDecodeFailure {
    RestartAttempted,
    Blocked,
}

struct AnimationStream {
    queued: VecDeque<FrameData>,
    next_frame_at: Instant,
    exhausted: bool,
    loop_frames_remaining: usize,
    loop_start_cooldown_frames: usize,
    fill_in_flight: bool,
    restart_pending: bool,
    canvas_w: u32,
    canvas_h: u32,
    gpu_safety_side: u32,
    revision: u64,
    retry_at: Option<Instant>,
    retry_delay: Duration,
    decode_failure: Option<(RenderSignature, AnimationDecodeFailure)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimationRequest {
    Start(AnimationStartMode),
    Fill,
}

struct AnimationReady {
    frames: Arc<Vec<FrameData>>,
    current_frame: usize,
    next_frame_at: Instant,
    revision: u64,
    render_signature: RenderSignature,
}

impl AnimationReady {
    fn new(
        frames: Arc<Vec<FrameData>>,
        render_signature: RenderSignature,
        revision: u64,
        baseline: Instant,
    ) -> Self {
        let delay = frames
            .first()
            .map(|frame| {
                frame
                    .delay_ms
                    .max(crate::infra::image::decode::MIN_FRAME_DELAY_MS) as u64
            })
            .unwrap_or(3_600_000);
        Self {
            frames,
            current_frame: 0,
            next_frame_at: baseline + Duration::from_millis(delay),
            revision,
            render_signature,
        }
    }

    fn synchronize_initial_start(&mut self, baseline: Instant) {
        self.next_frame_at = baseline
            + Duration::from_millis(
                self.frames
                    .first()
                    .map(|frame| {
                        frame
                            .delay_ms
                            .max(crate::infra::image::decode::MIN_FRAME_DELAY_MS)
                            as u64
                    })
                    .unwrap_or(3_600_000),
            );
    }

    fn tick(&mut self, now: Instant) -> bool {
        if self.frames.len() <= 1 || now < self.next_frame_at {
            return false;
        }
        self.current_frame = (self.current_frame + 1) % self.frames.len();
        self.revision = self.revision.wrapping_add(1);
        let delay = self.frames[self.current_frame]
            .delay_ms
            .max(crate::infra::image::decode::MIN_FRAME_DELAY_MS);
        self.next_frame_at = now + Duration::from_millis(delay as u64);
        true
    }

    fn frame(&self, render_signature: RenderSignature) -> Option<&FrameData> {
        (self.render_signature == render_signature)
            .then(|| self.frames.get(self.current_frame))
            .flatten()
    }
}

impl AnimationStream {
    fn new(frames: &[FrameData], exhausted: bool) -> Self {
        let queued = frames.iter().cloned().collect::<VecDeque<_>>();
        let delay = queued
            .front()
            .map(|frame| {
                frame
                    .delay_ms
                    .max(crate::infra::image::decode::MIN_FRAME_DELAY_MS) as u64
            })
            .unwrap_or(3_600_000);
        Self {
            queued,
            next_frame_at: Instant::now() + std::time::Duration::from_millis(delay),
            loop_frames_remaining: if exhausted { frames.len() } else { 0 },
            loop_start_cooldown_frames: if exhausted { frames.len() } else { 0 },
            exhausted,
            fill_in_flight: false,
            restart_pending: false,
            canvas_w: 0,
            canvas_h: 0,
            gpu_safety_side: 0,
            revision: 1,
            retry_at: None,
            retry_delay: Duration::from_millis(50),
            decode_failure: None,
        }
    }

    fn with_render_target(mut self, canvas_w: u32, canvas_h: u32, max_tex_side: u32) -> Self {
        self.canvas_w = canvas_w;
        self.canvas_h = canvas_h;
        self.gpu_safety_side = crate::infra::worker::viewer_loader::animation_gpu_safety_side(
            canvas_w,
            canvas_h,
            max_tex_side,
        );
        self
    }

    fn synchronize_initial_start(&mut self, baseline: Instant) {
        let delay = self
            .queued
            .front()
            .map(|frame| {
                frame
                    .delay_ms
                    .max(crate::infra::image::decode::MIN_FRAME_DELAY_MS) as u64
            })
            .unwrap_or(3_600_000);
        self.next_frame_at = baseline + std::time::Duration::from_millis(delay);
    }

    fn target_changed(&self, canvas_w: u32, canvas_h: u32, max_tex_side: u32) -> bool {
        self.canvas_w != canvas_w
            || self.canvas_h != canvas_h
            || self.gpu_safety_side
                != crate::infra::worker::viewer_loader::animation_gpu_safety_side(
                    canvas_w,
                    canvas_h,
                    max_tex_side,
                )
    }

    fn append(&mut self, frames: &[FrameData], exhausted: bool, loop_append: bool) {
        let was_empty = self.queued.is_empty();
        let previous_len = self.queued.len();
        let available = ANIMATION_STREAM_HIGH_WATERMARK.saturating_sub(self.queued.len());
        let appended = frames.len().min(available);
        self.queued.extend(frames.iter().take(appended).cloned());
        let was_exhausted = self.exhausted;
        self.exhausted = exhausted;
        self.fill_in_flight = false;
        self.reset_retry();
        if exhausted && (loop_append || !was_exhausted) {
            self.loop_frames_remaining = previous_len.saturating_add(appended);
            self.loop_start_cooldown_frames = if loop_append {
                previous_len.saturating_add(appended)
            } else {
                0
            };
        }
        if was_empty && !self.queued.is_empty() {
            self.revision = self.revision.wrapping_add(1);
        } else if loop_append && previous_len == 1 && appended > 0 {
            // The final old frame has already used its delay while the loop
            // request was in flight. Show the appended first frame as soon as
            // the result is accepted.
            self.next_frame_at = Instant::now();
        }
    }

    fn defer_retry(&mut self, now: Instant) {
        self.fill_in_flight = false;
        self.retry_at = Some(now + self.retry_delay);
        self.retry_delay = Duration::from_millis(
            self.retry_delay
                .as_millis()
                .saturating_mul(2)
                .min(ANIMATION_RETRY_MAX_DELAY.as_millis()) as u64,
        );
    }

    fn handle_failure(
        &mut self,
        now: Instant,
        restart_request: bool,
        target: RenderSignature,
        failure: Option<AnimationStreamFailure>,
    ) {
        self.restart_pending = true;
        match failure {
            Some(AnimationStreamFailure::InvalidInput) => {}
            Some(AnimationStreamFailure::Decode) => {
                // A successful Start only validates the prefix. Keep the recovery
                // attempt across it so a corrupt later frame cannot loop forever.
                if !restart_request
                    && self.decode_failure
                        != Some((target, AnimationDecodeFailure::RestartAttempted))
                {
                    self.decode_failure = Some((target, AnimationDecodeFailure::RestartAttempted));
                    self.defer_retry(now);
                    return;
                }
            }
            _ => {
                self.defer_retry(now);
                return;
            }
        }
        self.fill_in_flight = false;
        self.retry_at = None;
        self.decode_failure = Some((target, AnimationDecodeFailure::Blocked));
    }

    fn decode_blocked(&self, target: RenderSignature) -> bool {
        self.decode_failure == Some((target, AnimationDecodeFailure::Blocked))
    }

    fn reset_retry(&mut self) {
        self.restart_pending = false;
        self.retry_at = None;
        self.retry_delay = Duration::from_millis(50);
    }

    fn retry_pending(&self, now: Instant) -> bool {
        self.retry_at.is_some_and(|retry_at| now < retry_at)
    }

    fn begin_request(&mut self, now: Instant, restart: bool) -> bool {
        if self.fill_in_flight || self.retry_pending(now) {
            return false;
        }
        // Consume the deadline at dispatch. Preserve the accumulated delay until success.
        self.retry_at = None;
        self.fill_in_flight = true;
        self.restart_pending = restart;
        true
    }

    fn next_request(&self, restart_stream: bool, max_tex_side: u32) -> Option<AnimationRequest> {
        if self.fill_in_flight {
            return None;
        }
        if restart_stream
            || self.restart_pending
            || self.target_changed(self.canvas_w, self.canvas_h, max_tex_side)
        {
            return Some(AnimationRequest::Start(AnimationStartMode::Replace));
        }
        if self.stream_should_loop() {
            return Some(AnimationRequest::Start(AnimationStartMode::LoopAppend));
        }
        self.stream_should_fill().then_some(AnimationRequest::Fill)
    }

    fn stream_should_fill(&self) -> bool {
        !self.exhausted
            && !self.fill_in_flight
            && self.queued.len() <= ANIMATION_STREAM_LOW_WATERMARK
    }

    fn stream_should_loop(&self) -> bool {
        self.exhausted
            && !self.queued.is_empty()
            && !self.fill_in_flight
            && self.queued.len() <= ANIMATION_STREAM_LOW_WATERMARK
            && self.loop_start_cooldown_frames == 0
    }

    fn tick(&mut self, now: Instant) {
        if self.queued.is_empty() {
            let delay = if self.exhausted { 3_600_000 } else { 16 };
            self.next_frame_at = now + std::time::Duration::from_millis(delay);
            return;
        }
        if now >= self.next_frame_at {
            if self.queued.len() > 1 {
                self.queued.pop_front();
                self.loop_frames_remaining = self.loop_frames_remaining.saturating_sub(1);
                self.loop_start_cooldown_frames = self.loop_start_cooldown_frames.saturating_sub(1);
                if let Some(frame) = self.queued.front() {
                    let delay = frame
                        .delay_ms
                        .max(crate::infra::image::decode::MIN_FRAME_DELAY_MS)
                        as u64;
                    self.next_frame_at = now + std::time::Duration::from_millis(delay);
                }
                self.revision = self.revision.wrapping_add(1);
            } else if self.exhausted && self.loop_frames_remaining > 0 {
                self.loop_frames_remaining = self.loop_frames_remaining.saturating_sub(1);
                self.loop_start_cooldown_frames = self.loop_start_cooldown_frames.saturating_sub(1);
                let delay = self
                    .queued
                    .front()
                    .map(|frame| {
                        frame
                            .delay_ms
                            .max(crate::infra::image::decode::MIN_FRAME_DELAY_MS)
                            as u64
                    })
                    .unwrap_or(16);
                self.next_frame_at = now + std::time::Duration::from_millis(delay);
            } else if !self.exhausted {
                // The GPUI timer represents Public's 16 ms repaint delay.
                self.next_frame_at = now + std::time::Duration::from_millis(16);
            }
        }
    }
}

struct InteractivePendingGroup {
    group_id: u64,
    generation: u64,
    page_left: Option<u32>,
    page_right: Option<u32>,
    left_request_id: Option<u64>,
    right_request_id: Option<u64>,
    left_page_revision: Option<u64>,
    right_page_revision: Option<u64>,
    left_result: Option<ViewerResult>,
    right_result: Option<ViewerResult>,
}

#[derive(Clone, Debug)]
struct ReadingSessionState {
    displayed_any_page: bool,
    reached_end: bool,
    resume_page: Option<usize>,
    page_count: usize,
    notification_in_flight: bool,
    notification_sent: bool,
}

impl ReadingSessionState {
    fn new() -> Self {
        Self {
            displayed_any_page: false,
            reached_end: false,
            resume_page: None,
            page_count: 0,
            notification_in_flight: false,
            notification_sent: false,
        }
    }

    fn record_display_commit(
        &mut self,
        left_page: Option<u32>,
        right_page: Option<u32>,
        page_count: usize,
    ) {
        // The close request owns the final snapshot while the GPUI window stays
        // alive for its asynchronous ACK; late render commits must not replace it.
        if self.notification_in_flight || self.notification_sent {
            return;
        }
        if left_page.is_none() && right_page.is_none() {
            return;
        }
        self.displayed_any_page = true;
        self.resume_page = left_page.or(right_page).map(|page| page as usize);
        if page_count > 0 {
            self.page_count = page_count;
            if let Some(last_page) = page_count.checked_sub(1).map(|page| page as u32) {
                self.reached_end = left_page == Some(last_page) || right_page == Some(last_page);
            }
        }
    }

    fn begin_notification(&mut self) -> Option<ReadingSessionSnapshot> {
        if self.notification_sent || self.notification_in_flight {
            return None;
        }
        self.notification_in_flight = true;
        Some(ReadingSessionSnapshot {
            displayed_any_page: self.displayed_any_page,
            reached_end: self.reached_end,
            resume_page: self.resume_page,
            page_count: self.page_count,
        })
    }

    fn complete_notification(&mut self) {
        self.notification_in_flight = false;
        self.notification_sent = true;
    }

    fn discard_notification(&mut self) {
        self.notification_in_flight = false;
        self.notification_sent = true;
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ReadingSessionSnapshot {
    pub(crate) displayed_any_page: bool,
    pub(crate) reached_end: bool,
    pub(crate) resume_page: Option<usize>,
    pub(crate) page_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoundaryPreviewDirection {
    Previous,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BoundaryPreviewProbe {
    direction: BoundaryPreviewDirection,
    in_flight: bool,
    request_id: Option<u64>,
}

#[derive(Clone, Debug)]
enum BoundaryPreviewState {
    Hidden,
    Loading(BoundaryPreviewProbe),
    Ready {
        probe: BoundaryPreviewProbe,
        book: BookMeta,
        thumbnail_ready: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) struct BoundaryPreviewReadyView<'a> {
    pub(super) direction: BoundaryPreviewDirection,
    pub(super) book: &'a BookMeta,
}

pub struct ViewerDocument {
    pub path: PathBuf,
    pub(super) opened_source_revision: SourceRevision,
    pub page_entry_names: Vec<String>,
    pub page_count: u32,
    initial_load_pending: bool,
    pub page_display_labels: Vec<String>,
    pub current: u32,
    pub displayed_current: Option<u32>,
    requested_current: u32,
    display_request_nav_id: u64,
    visible_commit_pending: bool,
    active_animation_stream_view: Option<u32>,
    animation_stream_request_ids: [Option<u64>; 2],
    animation_stream_request_kinds: [Option<ViewerRequestKind>; 2],
    navigation_mode: NavigationMode,
    last_navigation_input_at: Option<Instant>,
    navigation_consecutive_count: u32,
    slideshow_active: bool,
    slideshow_interval_secs: f32,
    slideshow_next_at: Option<Instant>,
    slideshow_arm_on_display: bool,
    pub direction: ReadingDirection,
    pub spread: SpreadMode,
    pub spread_setting: SpreadMode,
    pub cover_blank: bool,
    page_map: Option<Arc<BookPageMap>>,
    auto_plan: Option<Arc<AutoSpreadPlan>>,
    pub quality: ViewerQuality,
    reading_session: ReadingSessionState,
    boundary_preview: BoundaryPreviewState,
    pub generation: u64,
    spad_session_id: u64,
    spad_generation: u64,
    active_nav_id: u64,
    interactive_generation: u64,
    pub ready: HashMap<u32, Arc<Vec<FrameData>>>,
    ready_signatures: HashMap<u32, PageRenderSignatureKey>,
    display_result_pages: HashSet<u32>,
    interactive_bgra_cache: BgraPageCache,
    background_bgra_cache: Arc<RwLock<BgraPageCache>>,
    prefetch_dir: i32,
    prefetch_anchor_view: u32,
    pending_interactive_group: Option<InteractivePendingGroup>,
    interactive_inflight_even_page: Option<u32>,
    interactive_inflight_odd_page: Option<u32>,
    page_revisions: HashMap<u32, u64>,
    l2_page_keys: HashMap<u32, HashMap<PageRenderSignatureKey, u64>>,
    animations: HashMap<u32, AnimationStream>,
    ready_animations: HashMap<u32, AnimationReady>,
    animated_pages: HashSet<u32>,
    pub errors: HashMap<u32, String>,
    pub viewport: (u32, u32),
    full_equivalent_viewport: (u32, u32),
    max_texture_side: u32,
    viewport_observed: bool,
    viewport_reconcile_pending: bool,
    pub l2_budget_bytes: usize,
    l2_total_budget_bytes: usize,
    spad_ram_ratio_percent: u8,
    spad_adjacent_book_count: usize,
    spad_early_start_threshold_percent: Option<usize>,
    spad_display_stable: bool,
    loader: Arc<ViewerLoader>,
    l2_manager: ViewerWorkerManagerHandle,
    last_l2_cache_revision: u64,
    l2_status: L2StreamingStatus,
    wake_rx: Option<mpsc::Receiver<()>>,
    requests: HashMap<u64, u32>,
    interactive_request_plan_cache: Option<InteractiveRequestPlanCache>,
    spad_schedules: HashMap<(bool, PathBuf), SpadBookSchedule>,
    pub(super) open_book: super::book_access::OpenBook,
}

pub(super) struct NavigationInputSnapshot {
    mode: NavigationMode,
    last_input_at: Option<Instant>,
    consecutive_count: u32,
}

const FOLLOW_LATEST_THRESHOLD: Duration = Duration::from_millis(180);
const NAV_CONSECUTIVE_WINDOW: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavigationMode {
    Sequential,
    FollowLatest,
}

#[derive(Clone, Copy)]
pub(super) struct ViewerDocumentOpenOptions {
    pub(super) direction_default: ReadingDirection,
    pub(super) quality_default: ViewerQuality,
    pub(super) background_workers: usize,
    pub(super) l2_budget_bytes: usize,
    pub(super) spad_ram_ratio_percent: u8,
    pub(super) max_texture_side: u32,
    pub(super) resume_enabled: bool,
    pub(super) requested_start_page: Option<u32>,
    pub(super) map_make_skip: bool,
    pub(super) fresh_cbz_page_map: bool,
    pub(super) snapshot_only: bool,
    pub(super) prepare_spad_storage: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ViewerPollOutcome {
    pub changed: bool,
    pub requeue_visible: bool,
    pub display_error: bool,
    pub animation_recheck: bool,
}

pub struct ViewerOpen {
    pub model: ViewerDocument,
}

#[derive(Clone)]
struct SpadTargetState {
    pub path: PathBuf,
    _book_state: ViewerBookState,
    entry_page: u32,
    pub page_count: Option<u32>,
    layout_hint: Option<SpadTargetLayoutHint>,
    quality: ViewerQuality,
}

#[derive(Clone)]
pub struct SpadTargetLayoutSettings {
    pub spread_setting: SpreadMode,
    pub cover_blank: bool,
    pub quality: ViewerQuality,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpadDecodeLayoutSource {
    CurrentLayout,
    TargetPageMap,
}

impl SpadDecodeLayoutSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::CurrentLayout => "current_layout",
            Self::TargetPageMap => "target_page_map",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpadTargetLayoutHint {
    source: SpadDecodeLayoutSource,
    page_count: u32,
    resolved_entry_page: u32,
    effective_spread: bool,
}

#[derive(Clone, Copy)]
struct SpadResolvedDecodeTarget {
    source: SpadDecodeLayoutSource,
    effective_spread: bool,
    decode_w: u32,
    decode_h: u32,
    two_page_bgra_bytes: usize,
}

#[derive(Clone, Copy, Debug, Default)]
struct SpadBudgetPlan {
    prev_guaranteed_bytes: usize,
    next_guaranteed_bytes: usize,
    prev_extra_budget_bytes: usize,
    next_extra_budget_bytes: usize,
    prev_total_budget_bytes: usize,
    next_total_budget_bytes: usize,
    l2_effective_bytes: usize,
}

#[derive(Clone)]
pub(super) struct AdjacentPreloadPage {
    pub frames: Arc<Vec<FrameData>>,
    pub is_animation_stream: bool,
    pub render_signature: PageRenderSignatureKey,
    pub content_revision: u64,
}

#[derive(Clone)]
pub(super) struct SpadPromotionPage {
    pub page: u32,
    pub frames: Arc<Vec<FrameData>>,
    pub render_signature: PageRenderSignatureKey,
    pub content_revision: u64,
    pub target_path: PathBuf,
    pub session: u64,
    pub generation: u64,
    pub target_page_count: Option<u32>,
}

struct SpadBookSchedule {
    target: SpadTargetState,
    scheduled_pages: Vec<u32>,
    next_dispatch_index: usize,
    failed_pages: HashSet<u32>,
    guaranteed_bytes: usize,
    extra_budget_bytes: usize,
    max_bytes: usize,
    current_bytes: usize,
    ready_pages: BTreeMap<u32, AdjacentPreloadPage>,
    exhausted: bool,
    inflight: Option<SpadRequest>,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SpadCacheDebugSnapshot {
    pub(super) ready_pages: usize,
    pub(super) used_bytes: usize,
    pub(super) budget_bytes: usize,
    pub(super) state: &'static str,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum L2CacheDebugSnapshot {
    NotAcquired,
    OldGeneration,
    DifferentBook,
    Failed,
    Current {
        pages: usize,
        used_bytes: usize,
        budget_bytes: usize,
    },
}

#[derive(Clone)]
struct SpadRequest {
    request_id: u64,
    path: PathBuf,
    page: u32,
    session: u64,
    generation: u64,
    forward: bool,
    render_signature: PageRenderSignatureKey,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpadDispatchScope {
    GuaranteedOnly,
    All,
}

fn spad_page_dispatch_allowed(scope: SpadDispatchScope, ready_page_count: usize) -> bool {
    scope == SpadDispatchScope::All || ready_page_count < 2
}

fn ensure_spad_scheduled_pages(schedule: &mut SpadBookSchedule) {
    if !schedule.scheduled_pages.is_empty() {
        return;
    }
    let Some(page_count) = schedule
        .target
        .page_count
        .filter(|page_count| *page_count > 0)
    else {
        schedule.scheduled_pages.push(schedule.target.entry_page);
        schedule
            .scheduled_pages
            .push(schedule.target.entry_page.saturating_add(1));
        return;
    };
    let entry = if schedule.target.entry_page < page_count {
        schedule.target.entry_page
    } else {
        0
    };
    schedule.target.entry_page = entry;
    schedule.scheduled_pages.push(entry);
    for page in entry.saturating_add(1)..page_count {
        schedule.scheduled_pages.push(page);
    }
    if schedule.scheduled_pages.len() < 2 && entry > 0 {
        schedule.scheduled_pages.push(entry - 1);
    }
}

fn advance_spad_cursor(schedule: &mut SpadBookSchedule) {
    while schedule
        .scheduled_pages
        .get(schedule.next_dispatch_index)
        .is_some_and(|page| {
            schedule.ready_pages.contains_key(page) || schedule.failed_pages.contains(page)
        })
    {
        schedule.next_dispatch_index += 1;
    }
}

fn mark_spad_page_failed(schedule: &mut SpadBookSchedule, page: u32) {
    schedule.failed_pages.insert(page);
    advance_spad_cursor(schedule);
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum L2ReadyUnavailable {
    Busy,
    Changed,
    Failed,
}

pub(super) struct VisibleStaticSource {
    pub(super) key: PageRenderSignatureKey,
    pub(super) frames: Arc<Vec<FrameData>>,
    pub(super) content_revision: Option<u64>,
}

fn update_spad_capacity(schedule: &mut SpadBookSchedule, max_bytes: usize) {
    if max_bytes == schedule.max_bytes {
        return;
    }
    schedule.max_bytes = max_bytes;
    // Capacity is an explicit input change, so a page that previously failed
    // admission may be retried under the new budget.
    schedule.failed_pages.clear();
    // Retain the existing dispatch priority, including the entry-page fallback.
    for page in schedule.scheduled_pages.iter().rev() {
        if schedule.current_bytes <= max_bytes {
            break;
        }
        if let Some(ready) = schedule.ready_pages.remove(page) {
            schedule.current_bytes -=
                BgraPageCache::static_bgra_bytes(&ready.frames).unwrap_or_default();
        }
    }
    schedule.next_dispatch_index = 0;
    advance_spad_cursor(schedule);
    schedule.exhausted = schedule.current_bytes >= max_bytes;
}

impl ViewerDocument {
    #[cfg(debug_assertions)]
    pub(super) fn l2_cache_debug_snapshot(&self) -> L2CacheDebugSnapshot {
        let status = &self.l2_status;
        let Some(status_book_id) = status.book_id.as_ref() else {
            return L2CacheDebugSnapshot::NotAcquired;
        };
        if status_book_id != &crate::domain::archive::BookId::from_path(&self.path) {
            return L2CacheDebugSnapshot::DifferentBook;
        }
        if !self.l2_status_is_current() {
            return L2CacheDebugSnapshot::OldGeneration;
        }
        if status.failed {
            return L2CacheDebugSnapshot::Failed;
        }
        L2CacheDebugSnapshot::Current {
            pages: status.cached_page_count,
            used_bytes: status.current_bytes,
            budget_bytes: status.max_bytes,
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn spad_cache_debug_snapshot(
        &self,
        forward: bool,
    ) -> Option<SpadCacheDebugSnapshot> {
        let schedule = self
            .spad_schedules
            .iter()
            .find_map(|((direction, _), schedule)| (*direction == forward).then_some(schedule))?;
        let state = if schedule.inflight.is_some() {
            "decoding"
        } else if schedule.exhausted || schedule.current_bytes >= schedule.max_bytes {
            "budget stop"
        } else if !schedule.scheduled_pages.is_empty()
            && schedule.next_dispatch_index >= schedule.scheduled_pages.len()
        {
            if schedule.failed_pages.is_empty() {
                "idle"
            } else {
                "no candidates"
            }
        } else {
            match self.spad_dispatch_scope() {
                Err(reason) => reason,
                Ok(scope) if !spad_page_dispatch_allowed(scope, schedule.ready_pages.len()) => {
                    "waiting L2"
                }
                Ok(_) => "idle",
            }
        };
        Some(SpadCacheDebugSnapshot {
            ready_pages: schedule.ready_pages.len(),
            used_bytes: schedule.current_bytes,
            budget_bytes: schedule.max_bytes,
            state,
        })
    }

    fn boundary_preview_loading(direction: BoundaryPreviewDirection) -> BoundaryPreviewState {
        BoundaryPreviewState::Loading(BoundaryPreviewProbe {
            direction,
            in_flight: false,
            request_id: None,
        })
    }

    fn build_spad_target(
        &self,
        book: AdjacentBook,
        settings: SpadTargetLayoutSettings,
    ) -> SpadTargetState {
        let start_page = book.book_state.start_page.unwrap_or(0) as u32;
        let mut entry_page = start_page;
        let quality = settings.quality;
        let layout_hint =
            try_load_existing_viewer_page_map_for_spad(&book.path).and_then(|page_map| {
                let page_count = u32::try_from(page_map.page_count()).ok()?;
                if entry_page >= page_count {
                    return None;
                }
                let effective_spread = match settings.spread_setting.clone() {
                    SpreadMode::Single => false,
                    SpreadMode::Spread => {
                        !(settings.cover_blank && entry_page == 0)
                            && entry_page.saturating_add(1) < page_count
                    }
                    SpreadMode::Auto => {
                        let plan = build_auto_spread_plan(&page_map, settings.cover_blank)?;
                        let (anchor_page, page_right) = plan.pages_for_logical_page(entry_page)?;
                        if anchor_page != entry_page {
                            tracing::debug!(
                                path = %book.path.display(),
                                start_page = entry_page,
                                anchor_page,
                                "spad.target_layout.auto_anchor"
                            );
                            entry_page = anchor_page;
                        }
                        page_right.is_some()
                    }
                };
                Some(SpadTargetLayoutHint {
                    source: SpadDecodeLayoutSource::TargetPageMap,
                    page_count,
                    resolved_entry_page: entry_page,
                    effective_spread,
                })
            });
        match layout_hint {
            Some(hint) => tracing::debug!(
                path = %book.path.display(),
                page_count = hint.page_count,
                entry_page = hint.resolved_entry_page,
                effective_spread = hint.effective_spread,
                source = hint.source.as_str(),
                "spad.target_layout.cache_hit"
            ),
            None => tracing::debug!(
                path = %book.path.display(),
                "spad.target_layout.cache_miss"
            ),
        }
        let page_count = book
            .page_count
            .or_else(|| layout_hint.map(|hint| hint.page_count));
        SpadTargetState {
            path: book.path,
            _book_state: book.book_state,
            entry_page,
            page_count,
            layout_hint,
            quality,
        }
    }

    fn total_l2_bgra_budget_bytes(&self) -> usize {
        self.l2_total_budget_bytes
    }

    fn resolve_spad_decode_target(
        &self,
        layout_hint: Option<SpadTargetLayoutHint>,
        full_equivalent_w: u32,
        full_equivalent_h: u32,
        current_decode_w: u32,
        current_decode_h: u32,
        current_effective_spread: bool,
    ) -> SpadResolvedDecodeTarget {
        let source = layout_hint
            .map(|hint| hint.source)
            .unwrap_or(SpadDecodeLayoutSource::CurrentLayout);
        let effective_spread = layout_hint
            .map(|hint| hint.effective_spread)
            .unwrap_or(current_effective_spread);
        let decode_w = layout_hint
            .map(|hint| request_display_width_for_pair(full_equivalent_w, hint.effective_spread))
            .unwrap_or(current_decode_w);
        let decode_h = layout_hint
            .map(|_| full_equivalent_h)
            .unwrap_or(current_decode_h);
        SpadResolvedDecodeTarget {
            source,
            effective_spread,
            decode_w,
            decode_h,
            two_page_bgra_bytes:
                crate::domain::viewer_policy::decode_layout::static_bgra_bytes_for_decode(
                    decode_w, decode_h, 2,
                ),
        }
    }

    fn build_spad_budget_plan(
        &self,
        full_equivalent_w: u32,
        full_equivalent_h: u32,
        current_decode_w: u32,
        current_decode_h: u32,
        prev: Option<&SpadTargetState>,
        next: Option<&SpadTargetState>,
    ) -> SpadBudgetPlan {
        let total_bytes = self.total_l2_bgra_budget_bytes();
        let current_effective_spread = current_decode_w != full_equivalent_w;
        let prev_decode_target = self.resolve_spad_decode_target(
            prev.and_then(|target| target.layout_hint),
            full_equivalent_w,
            full_equivalent_h,
            current_decode_w,
            current_decode_h,
            current_effective_spread,
        );
        let next_decode_target = self.resolve_spad_decode_target(
            next.and_then(|target| target.layout_hint),
            full_equivalent_w,
            full_equivalent_h,
            current_decode_w,
            current_decode_h,
            current_effective_spread,
        );
        let prev_guaranteed_bytes = prev.map_or(0, |_| prev_decode_target.two_page_bgra_bytes);
        let next_guaranteed_bytes = next.map_or(0, |_| next_decode_target.two_page_bgra_bytes);
        let extra_spad_bytes =
            total_bytes.saturating_mul(usize::from(self.spad_ram_ratio_percent)) / 100;
        let prev_extra_budget_bytes = if prev.is_some() { extra_spad_bytes } else { 0 };
        let next_extra_budget_bytes = if next.is_some() { extra_spad_bytes } else { 0 };
        let prev_total_budget_bytes = prev_guaranteed_bytes.saturating_add(prev_extra_budget_bytes);
        let next_total_budget_bytes = next_guaranteed_bytes.saturating_add(next_extra_budget_bytes);
        let reserved = prev_extra_budget_bytes.saturating_add(next_extra_budget_bytes);
        let minimum_l2_bytes = 1024 * 1024;
        let l2_effective_bytes = total_bytes
            .saturating_sub(reserved)
            .max(minimum_l2_bytes)
            .min(total_bytes.max(minimum_l2_bytes));
        SpadBudgetPlan {
            prev_guaranteed_bytes,
            next_guaranteed_bytes,
            prev_extra_budget_bytes,
            next_extra_budget_bytes,
            prev_total_budget_bytes,
            next_total_budget_bytes,
            l2_effective_bytes,
        }
    }

    fn refresh_spad_budget_plan(&mut self) {
        if self.viewport_reconcile_pending {
            return;
        }
        let prev = self
            .spad_schedules
            .iter()
            .find(|((forward, _), _)| !*forward)
            .map(|(_, schedule)| schedule)
            .map(|schedule| schedule.target.clone());
        let next = self
            .spad_schedules
            .iter()
            .find(|((forward, _), _)| *forward)
            .map(|(_, schedule)| schedule)
            .map(|schedule| schedule.target.clone());
        let displayed_page = self.displayed_current.unwrap_or(self.current);
        let current_request = self.make_request(displayed_page, false);
        let plan = self.build_spad_budget_plan(
            self.full_equivalent_viewport.0,
            self.full_equivalent_viewport.1,
            current_request.display_w,
            current_request.display_h,
            prev.as_ref(),
            next.as_ref(),
        );
        self.spad_adjacent_book_count = usize::from(prev.is_some()) + usize::from(next.is_some());
        self.l2_budget_bytes =
            plan.l2_effective_bytes.saturating_add(1024 * 1024 - 1) / (1024 * 1024) * (1024 * 1024);
        for ((forward, _), schedule) in &mut self.spad_schedules {
            let (guaranteed_bytes, extra_budget_bytes, max_bytes) = if *forward {
                (
                    plan.next_guaranteed_bytes,
                    plan.next_extra_budget_bytes,
                    plan.next_total_budget_bytes,
                )
            } else {
                (
                    plan.prev_guaranteed_bytes,
                    plan.prev_extra_budget_bytes,
                    plan.prev_total_budget_bytes,
                )
            };
            schedule.guaranteed_bytes = guaranteed_bytes;
            schedule.extra_budget_bytes = extra_budget_bytes;
            update_spad_capacity(schedule, max_bytes);
        }
        self.refresh_background_streaming();
    }

    pub(super) fn source_revision(path: &Path) -> SourceRevision {
        let Ok(metadata) = std::fs::metadata(path) else {
            return SourceRevision::Unknown;
        };
        match metadata.modified() {
            Ok(modified) => SourceRevision::from_file_state(metadata.len(), Some(modified)),
            Err(_) => SourceRevision::Unknown,
        }
    }

    pub(super) fn open(
        path: PathBuf,
        open_book: super::book_access::OpenBook,
        override_settings: FileSettings,
        options: ViewerDocumentOpenOptions,
    ) -> Result<Self> {
        let ViewerDocumentOpenOptions {
            direction_default,
            quality_default,
            background_workers,
            l2_budget_bytes,
            spad_ram_ratio_percent,
            max_texture_side,
            resume_enabled,
            requested_start_page,
            map_make_skip,
            fresh_cbz_page_map,
            snapshot_only,
            prepare_spad_storage,
        } = options;
        // Book preparation runs outside the App borrow, including when opening
        // a book after a navigation reply. Resolving storage can pump Win32 messages.
        let spad_early_start_threshold_percent = prepare_spad_storage
            .then(|| crate::infra::worker::spad_early_start_threshold_percent(&path));
        let opened_source_revision = Self::source_revision(&path);
        let page_entry_names = viewer_page_entry_names(&path).unwrap_or_default();
        let page_display_labels = viewer_page_display_labels(&path).unwrap_or_default();
        // The shared AutoSpreadPlan from the domain layer is authoritative.
        // Exact same BookPageMap revision/cache and same 1.1 portrait rule.
        let page_map = if snapshot_only {
            None
        } else if fresh_cbz_page_map {
            anyhow::ensure!(
                open_book.source().matches_path(&path),
                "archive identity changed before Page Map rebuild"
            );
            let page_map = match bootstrap_viewer_page_map_fresh_cbz(&book_meta_from_path(&path)) {
                ViewerPageMapMode::Mapped(map) => Some(map),
                ViewerPageMapMode::Unavailable => None,
            };
            anyhow::ensure!(
                page_map.is_some() && open_book.source().matches_path(&path),
                "a fresh FAST Page Map could not be created for the edited archive"
            );
            page_map
        } else {
            match bootstrap_viewer_page_map(&book_meta_from_path(&path), map_make_skip) {
                ViewerPageMapMode::Mapped(map) => Some(map),
                ViewerPageMapMode::Unavailable => None,
            }
        };
        let auto_plan = page_map
            .as_ref()
            .and_then(|map| build_auto_spread_plan(map.as_ref(), override_settings.cover_blank))
            .map(Arc::new);
        let spread_setting =
            normalize_spread_setting(override_settings.spread_mode.clone(), auto_plan.is_some());
        let (tx, wake_rx) = mpsc::channel();
        let loader_wake_tx = tx.clone();

        let loader = Arc::new(ViewerLoader::spawn(
            RepaintNotifier::new(move || {
                let _ = loader_wake_tx.send(());
            }),
            background_workers.max(1),
        )?);
        let quality = override_settings
            .quality_override
            .unwrap_or(quality_default);
        let direction = crate::domain::app_settings::effective_reading_direction(
            override_settings.reading_direction_override,
            direction_default,
        );
        let current = crate::infra::ipc::viewer_start_page_from_settings(
            resume_enabled,
            &override_settings,
            requested_start_page.map(|page| page as usize),
        )
        .unwrap_or(0) as u32;
        let l2_total_budget_bytes = l2_budget_bytes;
        let initial_protected_pages = HashSet::new();
        let mut interactive_bgra_cache = BgraPageCache::new();
        interactive_bgra_cache.set_max_bytes_with_context(
            l2_total_budget_bytes,
            current,
            &initial_protected_pages,
        );
        let manager_wake_tx = tx.clone();
        let l2_manager = ViewerWorkerManagerHandle::spawn(
            Arc::clone(&loader),
            RepaintNotifier::new(move || {
                let _ = manager_wake_tx.send(());
            }),
        );
        let background_bgra_cache = l2_manager.bg_bgra_cache();
        let last_l2_cache_revision = background_bgra_cache
            .try_read()
            .map(|cache| cache.mutation_revision())
            .unwrap_or_default();
        Ok(Self {
            path,
            opened_source_revision,
            page_entry_names,
            // Public keeps the model count unknown until the first display
            // result (or a matching SPAD batch) supplies it.
            page_count: 0,
            initial_load_pending: true,
            page_display_labels,
            current,
            displayed_current: None,
            requested_current: current,
            display_request_nav_id: 1,
            visible_commit_pending: false,
            active_animation_stream_view: None,
            animation_stream_request_ids: [None; 2],
            animation_stream_request_kinds: [None; 2],
            navigation_mode: NavigationMode::Sequential,
            last_navigation_input_at: None,
            navigation_consecutive_count: 0,
            slideshow_active: false,
            slideshow_interval_secs: clamp_slideshow_interval_secs(
                override_settings.slideshow_interval_secs,
            ),
            slideshow_next_at: None,
            slideshow_arm_on_display: false,
            direction,
            spread: spread_setting.clone(),
            spread_setting,
            cover_blank: override_settings.cover_blank,
            page_map,
            auto_plan,
            quality,
            reading_session: ReadingSessionState::new(),
            boundary_preview: BoundaryPreviewState::Hidden,
            generation: 1,
            spad_session_id: 0,
            spad_generation: 0,
            active_nav_id: 1,
            interactive_generation: 0,
            ready: HashMap::new(),
            ready_signatures: HashMap::new(),
            display_result_pages: HashSet::new(),
            interactive_bgra_cache,
            background_bgra_cache,
            prefetch_dir: 0,
            prefetch_anchor_view: 0,
            pending_interactive_group: None,
            interactive_inflight_even_page: None,
            interactive_inflight_odd_page: None,
            page_revisions: HashMap::new(),
            l2_page_keys: HashMap::new(),
            animations: HashMap::new(),
            ready_animations: HashMap::new(),
            animated_pages: HashSet::new(),
            errors: HashMap::new(),
            viewport: (1920, 1080),
            full_equivalent_viewport: (1920, 1080),
            max_texture_side: resolve_max_texture_side(Some(max_texture_side)),
            viewport_observed: false,
            viewport_reconcile_pending: false,
            l2_budget_bytes: l2_total_budget_bytes,
            l2_total_budget_bytes,
            spad_ram_ratio_percent: spad_ram_ratio_percent
                .clamp(SPAD_RAM_RATIO_MIN_PERCENT, SPAD_RAM_RATIO_MAX_PERCENT),
            spad_adjacent_book_count: 0,
            spad_early_start_threshold_percent,
            spad_display_stable: false,
            loader,
            l2_manager,
            last_l2_cache_revision,
            l2_status: L2StreamingStatus::default(),
            wake_rx: Some(wake_rx),
            requests: HashMap::new(),
            interactive_request_plan_cache: None,
            spad_schedules: HashMap::new(),
            open_book,
        })
    }

    pub fn set_viewport(
        &mut self,
        width: u32,
        height: u32,
        full_equivalent_width: u32,
        full_equivalent_height: u32,
    ) -> bool {
        let actual = (width.max(1), height.max(1));
        let full_equivalent = (full_equivalent_width.max(1), full_equivalent_height.max(1));
        let first_observation = !self.viewport_observed;
        self.viewport_observed = true;
        if self.viewport == actual
            && self.full_equivalent_viewport == full_equivalent
            && !first_observation
        {
            return false;
        }
        self.viewport = actual;
        self.full_equivalent_viewport = full_equivalent;
        if first_observation {
            self.refresh_spad_budget_plan();
            self.dispatch_spad_requests();
        } else {
            self.viewport_reconcile_pending = true;
            if self.pending_interactive_group.is_some() || self.requested_current != self.current {
                self.mark_view_reload();
            }
        }
        true
    }

    pub(super) fn reconcile_viewport_change(&mut self) -> bool {
        if !self.viewport_reconcile_pending {
            return false;
        }
        self.viewport_reconcile_pending = false;
        self.refresh_spad_budget_plan();
        self.dispatch_spad_requests();
        true
    }

    pub(super) fn set_spad_session_id(&mut self, session_id: u64) {
        self.spad_session_id = session_id;
    }

    pub(super) fn was_display_result_page(&self, page: u32) -> bool {
        self.display_result_pages.contains(&page)
    }

    pub(super) fn is_spad_promotion_current(&self, path: &Path, page: u32) -> bool {
        crate::util::path_eq::paths_equivalent_for_selection(path, &self.path)
            && page < self.page_count
    }

    pub fn set_max_texture_side(&mut self, max_texture_side: u32) -> bool {
        let max_texture_side = resolve_max_texture_side(Some(max_texture_side));
        if self.max_texture_side == max_texture_side {
            return false;
        }
        self.max_texture_side = max_texture_side;
        self.refresh_background_streaming();
        self.refresh_spad_budget_plan();
        self.dispatch_spad_requests();
        true
    }

    pub(super) fn take_spad_ready_pages_for_target(
        &self,
        target_path: &Path,
    ) -> Vec<SpadPromotionPage> {
        let mut pages = Vec::new();
        for forward in [false, true] {
            let Some(schedule) = self
                .spad_schedules
                .iter()
                .find(|((direction, _), schedule)| {
                    *direction == forward
                        && crate::util::path_eq::paths_equivalent_for_selection(
                            &schedule.target.path,
                            target_path,
                        )
                })
                .map(|(_, schedule)| schedule)
            else {
                continue;
            };
            for (page, preload) in &schedule.ready_pages {
                pages.push(SpadPromotionPage {
                    page: *page,
                    frames: Arc::clone(&preload.frames),
                    render_signature: preload.render_signature,
                    content_revision: preload.content_revision,
                    target_path: schedule.target.path.clone(),
                    session: self.spad_session_id,
                    generation: self.spad_generation,
                    target_page_count: schedule.target.page_count,
                });
            }
        }
        pages
    }

    pub(super) fn spad_ready_entries(
        &self,
    ) -> impl Iterator<Item = (bool, &Path, &BTreeMap<u32, AdjacentPreloadPage>)> {
        self.spad_schedules
            .iter()
            .map(|((forward, path), schedule)| (*forward, path.as_path(), &schedule.ready_pages))
    }

    pub(super) fn promote_spad_ready_pages_to_l1_future(
        &mut self,
        ready_pages: Vec<SpadPromotionPage>,
        current_display_w: u32,
        current_display_h: u32,
        current_max_tex_side: u32,
    ) -> Vec<SpadPromotionPage> {
        let mut compatible_pages = Vec::new();
        tracing::info!(
            ready_count = ready_pages.len(),
            target_path = %self.path.display(),
            page_count = self.page_count,
            current_display_w,
            current_display_h,
            current_max_tex_side,
            "spad.promote.begin"
        );
        let ready_batch_session = ready_pages.first().map(|ready| ready.session);
        let ready_batch_generation = ready_pages.first().map(|ready| ready.generation);
        if let Some(page_count) = ready_pages
            .iter()
            .filter(|ready| {
                crate::util::path_eq::paths_equivalent_for_selection(&ready.target_path, &self.path)
            })
            .filter(|ready| Some(ready.session) == ready_batch_session)
            .filter(|ready| Some(ready.generation) == ready_batch_generation)
            .filter_map(|ready| ready.target_page_count)
            .find(|page_count| *page_count > 0)
        {
            self.adopt_page_count_if_empty(page_count);
        }
        let displayed_page = self.displayed_current.unwrap_or(self.current);
        let display_request = self.make_request(displayed_page, false);
        let requirement = DisplayRequirement::from_display_request(
            self.quality,
            display_request.display_w,
            display_request.display_h,
            current_max_tex_side,
            self.full_equivalent_viewport.0,
        );
        for ready in ready_pages {
            let reason = if !crate::util::path_eq::paths_equivalent_for_selection(
                &ready.target_path,
                &self.path,
            ) {
                Some("target_mismatch")
            } else if Some(ready.session) != ready_batch_session {
                Some("session_mismatch")
            } else if Some(ready.generation) != ready_batch_generation {
                Some("generation_mismatch")
            } else if ready
                .target_page_count
                .is_some_and(|page_count| ready.page >= page_count)
                || (ready.target_page_count.is_none()
                    && self.page_count > 0
                    && ready.page >= self.page_count)
            {
                Some("page_out_of_range")
            } else if !ready
                .render_signature
                .render_signature
                .is_suitable_for(requirement)
            {
                Some("render_signature_mismatch")
            } else if BgraPageCache::static_bgra_bytes(ready.frames.as_ref()).is_none() {
                Some("non_static")
            } else {
                None
            };
            if let Some(reason) = reason {
                tracing::info!(page = ready.page, reason, "spad.promote.drop");
                continue;
            }
            compatible_pages.push(ready);
        }
        compatible_pages
    }

    pub(super) fn inherit_spad_early_start_threshold(&mut self, previous: &Self) {
        self.spad_early_start_threshold_percent = previous
            .spad_early_start_threshold_percent
            .or(self.spad_early_start_threshold_percent);
    }

    pub fn display_pages(&self) -> Vec<u32> {
        self.display_pages_for(self.current)
    }

    pub(super) fn boundary_preview_enabled(&self, allow_book_navigation: bool) -> bool {
        allow_book_navigation && !self.slideshow_active()
    }

    pub(super) fn boundary_preview_visible(&self, allow_book_navigation: bool) -> bool {
        self.boundary_preview_enabled(allow_book_navigation)
            && self.boundary_preview_ready_view().is_some()
    }

    pub(super) fn boundary_preview_can_trigger(&self, direction: BoundaryPreviewDirection) -> bool {
        if self.page_count == 0 {
            return false;
        }
        let base = self.current;
        let (page_left, page_right) = display_pages_for_physical_page(
            base,
            self.page_count,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        );
        let first_visible = page_left.or(page_right);
        let last_visible = page_right.or(page_left);
        match direction {
            BoundaryPreviewDirection::Previous => first_visible == Some(0),
            BoundaryPreviewDirection::Next => {
                last_visible == Some(self.page_count.saturating_sub(1))
            }
        }
    }

    pub(super) fn begin_boundary_preview(&mut self, direction: BoundaryPreviewDirection) {
        match &mut self.boundary_preview {
            BoundaryPreviewState::Hidden => {
                self.boundary_preview = Self::boundary_preview_loading(direction);
            }
            BoundaryPreviewState::Loading(probe) => {
                if probe.direction != direction {
                    self.boundary_preview = Self::boundary_preview_loading(direction);
                }
            }
            BoundaryPreviewState::Ready { probe, .. } => {
                if probe.direction != direction {
                    self.boundary_preview = Self::boundary_preview_loading(direction);
                }
            }
        }
    }

    pub(super) fn boundary_preview_needs_request(&self) -> bool {
        matches!(
            &self.boundary_preview,
            BoundaryPreviewState::Loading(BoundaryPreviewProbe {
                in_flight: false,
                request_id: None,
                ..
            })
        )
    }

    pub(super) fn boundary_preview_mark_request_sent(&mut self, request_id: u64) -> bool {
        let BoundaryPreviewState::Loading(probe) = &mut self.boundary_preview else {
            return false;
        };
        if probe.request_id.is_some() {
            return false;
        }
        probe.request_id = Some(request_id);
        probe.in_flight = true;
        true
    }

    pub(super) fn boundary_preview_direction_for_request(
        &self,
        request_id: u64,
    ) -> Option<BoundaryPreviewDirection> {
        match &self.boundary_preview {
            BoundaryPreviewState::Loading(probe) if probe.request_id == Some(request_id) => {
                Some(probe.direction)
            }
            _ => None,
        }
    }

    pub(super) fn boundary_preview_mark_ready(&mut self, request_id: u64, book: BookMeta) -> bool {
        let BoundaryPreviewState::Loading(probe) = &mut self.boundary_preview else {
            return false;
        };
        if probe.request_id != Some(request_id) {
            return false;
        }
        let direction = probe.direction;
        self.boundary_preview = BoundaryPreviewState::Ready {
            probe: BoundaryPreviewProbe {
                direction,
                in_flight: false,
                request_id: Some(request_id),
            },
            book,
            thumbnail_ready: false,
        };
        true
    }

    pub(super) fn boundary_preview_mark_ready_for_path(
        &mut self,
        request_id: u64,
        path: &Path,
    ) -> bool {
        let Some(book) = book_meta_for_preview_path(path) else {
            return false;
        };
        self.boundary_preview_mark_ready(request_id, book)
    }

    pub(super) fn boundary_preview_set_thumbnail(&mut self, request_id: u64) -> bool {
        let BoundaryPreviewState::Ready {
            probe,
            thumbnail_ready,
            ..
        } = &mut self.boundary_preview
        else {
            return false;
        };
        if probe.request_id != Some(request_id) {
            return false;
        }
        *thumbnail_ready = true;
        true
    }

    pub(super) fn boundary_preview_clear_if_matches(&mut self, request_id: u64) -> bool {
        let matches_request = match &self.boundary_preview {
            BoundaryPreviewState::Loading(probe) => probe.request_id == Some(request_id),
            BoundaryPreviewState::Ready { probe, .. } => probe.request_id == Some(request_id),
            BoundaryPreviewState::Hidden => false,
        };
        if matches_request {
            self.boundary_preview = BoundaryPreviewState::Hidden;
        }
        matches_request
    }

    pub(super) fn boundary_preview_direction(&self) -> Option<BoundaryPreviewDirection> {
        match &self.boundary_preview {
            BoundaryPreviewState::Loading(probe) | BoundaryPreviewState::Ready { probe, .. } => {
                Some(probe.direction)
            }
            BoundaryPreviewState::Hidden => None,
        }
    }

    pub(super) fn boundary_preview_request_id(&self) -> Option<u64> {
        match &self.boundary_preview {
            BoundaryPreviewState::Loading(probe) | BoundaryPreviewState::Ready { probe, .. } => {
                probe.request_id
            }
            BoundaryPreviewState::Hidden => None,
        }
    }

    pub(super) fn boundary_preview_ready_book(&self) -> Option<&BookMeta> {
        match &self.boundary_preview {
            BoundaryPreviewState::Ready { book, .. } => Some(book),
            _ => None,
        }
    }

    pub(super) fn boundary_preview_ready_view(&self) -> Option<BoundaryPreviewReadyView<'_>> {
        match &self.boundary_preview {
            BoundaryPreviewState::Ready {
                probe,
                book,
                thumbnail_ready: true,
            } => Some(BoundaryPreviewReadyView {
                direction: probe.direction,
                book,
            }),
            _ => None,
        }
    }

    pub(super) fn boundary_preview_clear(&mut self) {
        self.boundary_preview = BoundaryPreviewState::Hidden;
    }

    pub(super) fn close_boundary_preview(&mut self) {
        self.boundary_preview_clear();
    }

    pub(super) fn close_boundary_preview_on_successful_page_move(&mut self, moved: bool) {
        if moved {
            self.boundary_preview_clear();
        }
    }

    pub fn visible_current(&self) -> u32 {
        self.displayed_current.unwrap_or(self.current)
    }

    pub fn current_view_has_error(&self) -> bool {
        self.display_pages()
            .iter()
            .any(|page| self.errors.contains_key(page))
    }

    pub fn can_request_animation_streams(&self) -> bool {
        self.pending_interactive_group.is_none()
            && self.displayed_current == Some(self.current)
            && self
                .active_animation_stream_view
                .is_none_or(|view| view == self.visible_current())
            && !self.current_view_has_error()
    }

    pub fn display_pending(&self) -> bool {
        self.pending_interactive_group.is_some()
            || (self.displayed_current != Some(self.current) && !self.current_view_has_error())
    }

    pub(super) fn has_pending_interactive_group(&self) -> bool {
        self.pending_interactive_group.is_some()
    }

    pub fn navigation_mode_follow_latest(&self) -> bool {
        self.navigation_mode == NavigationMode::FollowLatest
    }

    pub fn navigation_consecutive_count(&self) -> u32 {
        self.navigation_consecutive_count
    }

    pub fn requested_current(&self) -> u32 {
        self.requested_current
    }

    pub fn slideshow_interval_secs(&self) -> f32 {
        self.slideshow_interval_secs
    }

    pub fn slideshow_active(&self) -> bool {
        self.slideshow_active
    }

    pub fn slideshow_next_at(&self) -> Option<Instant> {
        self.slideshow_next_at
    }

    pub fn slideshow_arm_on_display(&self) -> bool {
        self.slideshow_arm_on_display
    }

    pub fn stop_slideshow(&mut self) {
        self.slideshow_active = false;
        self.slideshow_next_at = None;
        self.slideshow_arm_on_display = false;
    }

    pub(super) fn arm_slideshow_from_now(&mut self, now: Instant) {
        self.slideshow_next_at = Some(now + Duration::from_secs_f32(self.slideshow_interval_secs));
        self.slideshow_arm_on_display = false;
    }

    pub(super) fn start_slideshow(&mut self, now: Instant, display_ready: bool) {
        self.slideshow_active = true;
        if display_ready {
            self.arm_slideshow_from_now(now);
        } else {
            self.slideshow_next_at = None;
            self.slideshow_arm_on_display = true;
        }
    }

    pub(super) fn mark_slideshow_wait_display(&mut self) {
        if self.slideshow_active {
            self.slideshow_next_at = None;
            self.slideshow_arm_on_display = true;
        }
    }

    pub(super) fn set_slideshow_interval_secs(&mut self, secs: f32, now: Instant) {
        self.slideshow_interval_secs = clamp_slideshow_interval_secs(secs);
        if self.slideshow_active {
            self.arm_slideshow_from_now(now);
        }
    }

    fn decode_navigation_base_page(&self) -> u32 {
        match self.navigation_mode {
            NavigationMode::FollowLatest => self.current,
            NavigationMode::Sequential => {
                if self.display_pending() {
                    self.requested_current
                } else {
                    self.displayed_current.unwrap_or(self.current)
                }
            }
        }
    }

    fn interactive_request_anchor_page(&self) -> WorkingSetAnchorPage {
        match self.spread_setting {
            SpreadMode::Single => WorkingSetAnchorPage::Single {
                requested_page: self.requested_current,
            },
            SpreadMode::Spread => WorkingSetAnchorPage::Spread {
                navigation_page: self
                    .decode_navigation_base_page()
                    .min(self.page_count.saturating_sub(1)),
            },
            SpreadMode::Auto => WorkingSetAnchorPage::Auto {
                navigation_page: self
                    .decode_navigation_base_page()
                    .min(self.page_count.saturating_sub(1)),
            },
        }
    }

    pub(super) fn register_navigation_input(&mut self, now: Instant) -> NavigationInputSnapshot {
        let previous = NavigationInputSnapshot {
            mode: self.navigation_mode,
            last_input_at: self.last_navigation_input_at,
            consecutive_count: self.navigation_consecutive_count,
        };
        self.navigation_consecutive_count = match self.last_navigation_input_at {
            Some(last) if now.saturating_duration_since(last) <= NAV_CONSECUTIVE_WINDOW => {
                self.navigation_consecutive_count.saturating_add(1)
            }
            _ => 1,
        };
        self.navigation_mode = match self.last_navigation_input_at {
            Some(last) if now.saturating_duration_since(last) <= FOLLOW_LATEST_THRESHOLD => {
                NavigationMode::FollowLatest
            }
            _ => NavigationMode::Sequential,
        };
        self.last_navigation_input_at = Some(now);
        previous
    }

    pub(super) fn restore_navigation_input(&mut self, snapshot: NavigationInputSnapshot) {
        self.navigation_mode = snapshot.mode;
        self.last_navigation_input_at = snapshot.last_input_at;
        self.navigation_consecutive_count = snapshot.consecutive_count;
    }

    pub(super) fn display_request_nav_id(&self) -> u64 {
        self.display_request_nav_id
    }

    pub(super) fn active_display_pages(&self) -> Vec<u32> {
        self.display_pages_for(self.requested_current)
    }

    pub(super) fn select_latest_display_request(&mut self) {
        self.cancel_pending_interactive();
        self.display_result_pages.clear();
        self.errors.clear();
        self.requested_current = self.current;
        self.display_request_nav_id = self.active_nav_id;
        self.visible_commit_pending = false;
        self.clear_animation_stream_state();
        self.loader
            .send_animation_stream_prune(self.active_nav_id, self.current);
        self.spad_display_stable = false;
    }

    pub fn visible_pages(&self) -> Vec<u32> {
        self.display_pages_for(self.visible_current())
    }

    fn display_pages_for(&self, anchor: u32) -> Vec<u32> {
        let (left, right) = display_pages_for_physical_page(
            anchor,
            self.page_count,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        );
        let mut pages = [left, right].into_iter().flatten().collect::<Vec<_>>();
        apply_reading_direction_order(&mut pages, self.direction);
        pages
    }

    pub fn next(&mut self) {
        self.navigate_step(true);
    }

    pub fn previous(&mut self) {
        self.navigate_step(false);
    }

    pub fn navigate_step(&mut self, forward: bool) {
        let base_page = self.current;
        let next_page = navigation_target_page(
            base_page,
            self.page_count,
            forward,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        );
        let Some(next_page) = next_page else {
            return;
        };
        if next_page != self.current {
            let direction = if forward { 1 } else { -1 };
            let preserve = self.navigation_mode == NavigationMode::FollowLatest
                && self.prefetch_dir == direction
                && self.displayed_current != Some(self.requested_current)
                && next_page.cmp(&self.current)
                    == if forward {
                        std::cmp::Ordering::Greater
                    } else {
                        std::cmp::Ordering::Less
                    };
            self.current = next_page;
            self.prefetch_dir = direction;
            if preserve && self.display_request_is_on_path(self.requested_current) {
                self.active_nav_id = self.active_nav_id.saturating_add(1);
            } else {
                self.mark_navigation_changed();
            }
        }
    }

    pub fn first(&mut self) {
        self.navigation_mode = NavigationMode::Sequential;
        if self.current != 0 || self.requested_current != 0 {
            self.prefetch_dir = 1;
            self.current = 0;
            self.mark_navigation_changed();
        }
    }

    pub fn last(&mut self) {
        self.navigation_mode = NavigationMode::Sequential;
        let previous_page = self.current;
        self.current = self.page_count.saturating_sub(1);
        if self.current != previous_page || self.requested_current != self.current {
            self.prefetch_dir = -1;
            self.mark_navigation_changed();
        }
    }

    pub fn seek(&mut self, page: u32) {
        self.navigation_mode = NavigationMode::Sequential;
        if self.page_count == 0 {
            return;
        }
        self.current = page.min(self.page_count - 1);
        self.mark_navigation_changed();
    }

    pub fn set_spread(&mut self, mode: SpreadMode, selected_page: u32) {
        self.spread = normalize_spread_setting(mode, self.auto_plan.is_some());
        self.spread_setting = self.spread.clone();
        self.current = selected_page.min(self.page_count.saturating_sub(1));
        self.requested_current = self.current;
        self.mark_view_reload();
    }

    pub fn set_cover_blank(&mut self, cover_blank: bool, selected_page: u32) {
        self.cover_blank = cover_blank;
        self.current = selected_page.min(self.page_count.saturating_sub(1));
        self.auto_plan = self
            .page_map
            .as_ref()
            .and_then(|map| build_auto_spread_plan(map.as_ref(), cover_blank))
            .map(Arc::new);
        self.requested_current = self.current;
        self.mark_view_reload();
    }

    pub fn auto_spread_available(&self) -> bool {
        self.auto_plan.is_some()
    }

    pub fn set_quality(&mut self, quality: ViewerQuality) {
        if self.quality == quality {
            return;
        }
        self.quality = quality;
        self.requested_current = self.current;
        self.interactive_bgra_cache = BgraPageCache::new();
        let protected_pages = self
            .interactive_cache_candidate_pages()
            .into_iter()
            .collect::<HashSet<_>>();
        self.interactive_bgra_cache.set_max_bytes_with_context(
            self.l2_total_budget_bytes,
            self.current,
            &protected_pages,
        );
        self.cancel_pending_interactive();
        self.clear_animation_stream_state();
        self.active_nav_id = self.active_nav_id.saturating_add(1);
        self.display_request_nav_id = self.active_nav_id;
        self.loader
            .send_animation_stream_prune(self.active_nav_id, self.current);
        let mut invalidated_pages = self
            .ready
            .keys()
            .copied()
            .filter(|page| {
                self.ready_signatures.get(page).is_none_or(|key| {
                    !key.render_signature
                        .is_suitable_for(self.display_requirement(*page))
                })
            })
            .collect::<HashSet<_>>();
        for page in self.display_pages() {
            let removed_animation = self.animations.remove(&page).is_some();
            let removed_error = self.errors.remove(&page).is_some();
            if removed_animation || removed_error {
                invalidated_pages.insert(page);
            }
        }
        for page in invalidated_pages {
            self.ready.remove(&page);
            self.ready_signatures.remove(&page);
            self.bump_page_revision(page);
        }
        self.spad_display_stable = false;
        self.l2_manager.clear_bg_admission_state();
    }

    pub fn set_reading_direction(
        &mut self,
        direction: ReadingDirection,
        settings: &mut SettingsStore,
    ) {
        settings.set_reading_direction_override(
            self.path.clone(),
            self.open_book.source(),
            Some(direction),
        );
        if self.direction != direction {
            self.mark_navigation_changed();
        }
        self.direction = direction;
    }

    fn mark_navigation_changed(&mut self) {
        self.active_nav_id = self.active_nav_id.saturating_add(1);
        self.select_latest_display_request();
        // Public drops the interactive L1 RGBA cache on every page request.
        // Keep a previous page's decoded pixels from consuming the active L2
        // budget or being reused after a failed navigation.
        self.interactive_bgra_cache = BgraPageCache::new();
        let protected_pages = self
            .interactive_cache_candidate_pages()
            .into_iter()
            .collect::<HashSet<_>>();
        self.interactive_bgra_cache.set_max_bytes_with_context(
            self.l2_total_budget_bytes,
            self.current,
            &protected_pages,
        );
        self.l2_manager.clear_bg_admission_state();
    }

    pub(super) fn mark_view_reload(&mut self) {
        self.active_nav_id = self.active_nav_id.saturating_add(1);
        self.select_latest_display_request();
        self.visible_commit_pending = self.displayed_current == Some(self.current);
    }

    fn clear_animation_stream_state(&mut self) {
        self.active_animation_stream_view = None;
        for request_id in self.animation_stream_request_ids.iter_mut() {
            if let Some(request_id) = request_id.take() {
                self.requests.remove(&request_id);
            }
        }
        self.animation_stream_request_kinds = [None; 2];
        for stream in self.animations.values_mut() {
            stream.fill_in_flight = false;
            stream.reset_retry();
            stream.decode_failure = None;
        }
    }

    fn cancel_pending_interactive(&mut self) {
        let stale_ids = self.requests.keys().copied().collect::<Vec<_>>();
        for request_id in stale_ids {
            self.requests.remove(&request_id);
        }
        self.pending_interactive_group = None;
        self.interactive_inflight_even_page = None;
        self.interactive_inflight_odd_page = None;
    }

    pub fn current_uses_pair_decode(&self) -> bool {
        self.page_uses_pair_decode(self.current)
    }

    fn page_uses_pair_decode(&self, page: u32) -> bool {
        effective_spread_for_page(
            page,
            self.page_count,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        )
    }

    fn make_request(&self, page: u32, interactive: bool) -> ViewerLoadRequest {
        let visible_pages = self.active_display_pages();
        let paired = (visible_pages.len() > 1 && visible_pages.contains(&page))
            || self.page_uses_pair_decode(page);
        ViewerLoadRequest {
            path: Arc::from(self.path.as_path()),
            view_idx: page,
            page_left: Some(page),
            page_right: None,
            // The shared loader treats display_w as the per-page decode target.
            display_w: request_display_width_for_pair(self.full_equivalent_viewport.0, paired),
            display_h: self.full_equivalent_viewport.1,
            full_equivalent_w: self.full_equivalent_viewport.0,
            quality: self.quality,
            max_tex_side: self.max_texture_side,
            frame_cache_cap: crate::infra::worker::viewer_loader::frame_cache_cap_from_worker_count(
                self.loader.background_worker_count,
            ),
            nav_id: if interactive {
                self.active_nav_id
            } else {
                self.generation
            },
            interactive,
        }
    }

    fn make_interactive_view_request(
        &self,
        anchor_page: u32,
        interactive: bool,
    ) -> ViewerLoadRequest {
        let (page_left, page_right) = display_pages_for_physical_page(
            anchor_page,
            self.page_count,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        );
        let effective_spread = effective_spread_for_page(
            anchor_page,
            self.page_count,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        );
        ViewerLoadRequest {
            path: Arc::from(self.path.as_path()),
            view_idx: anchor_page,
            page_left,
            page_right,
            display_w: request_display_width_for_pair(
                self.full_equivalent_viewport.0,
                effective_spread,
            ),
            display_h: self.full_equivalent_viewport.1,
            full_equivalent_w: self.full_equivalent_viewport.0,
            quality: self.quality,
            max_tex_side: self.max_texture_side,
            frame_cache_cap: crate::infra::worker::viewer_loader::frame_cache_cap_from_worker_count(
                self.loader.background_worker_count,
            ),
            nav_id: if interactive {
                self.display_request_nav_id
            } else {
                self.generation
            },
            interactive,
        }
    }

    pub fn display_requirement(&self, page: u32) -> DisplayRequirement {
        let request = self.make_request(page, true);
        DisplayRequirement::from_display_request(
            request.quality,
            request.display_w,
            request.display_h,
            request.max_tex_side,
            request.full_equivalent_w,
        )
    }

    fn interactive_cache_candidate_pages(&mut self) -> Vec<u32> {
        if self.page_count == 0 {
            return Vec::new();
        }
        const INTERACTIVE_DISPLAY_CANDIDATE_LIMIT: usize = 8;
        let anchor_page = self.interactive_request_anchor_page();
        let direction = Direction::from_nav_delta(self.prefetch_dir).unwrap_or(Direction::Forward);
        let key = InteractiveRequestCacheKey {
            entry_id: crate::domain::archive::BookId::from_path(&self.path),
            page_count: self.page_count,
            spread_mode: spread_mode_tag(self.spread_setting.clone()),
            quality: self.quality,
            display_w: self.full_equivalent_viewport.0,
            display_h: self.full_equivalent_viewport.1,
            max_tex_side: self.max_texture_side,
            working_set_anchor_page: anchor_page.navigation_page(),
            direction,
        };
        let cached_plan = self
            .interactive_request_plan_cache
            .as_ref()
            .filter(|cache| cache.key == key)
            .map(|cache| cache.plan.clone());
        let plan = if let Some(plan) = cached_plan {
            plan
        } else {
            let (plan, candidate_scan_count) = interactive_request_plan(
                anchor_page,
                direction,
                self.page_count,
                INTERACTIVE_DISPLAY_CANDIDATE_LIMIT,
            );
            tracing::trace!(
                "[interactive_request_plan] anchor_page={} direction={} page_count={} candidate_scan_count={} planned_pages={} limit={}",
                anchor_page.navigation_page(),
                direction.as_str(),
                self.page_count,
                candidate_scan_count,
                plan.page_count(),
                INTERACTIVE_DISPLAY_CANDIDATE_LIMIT
            );
            self.interactive_request_plan_cache = Some(InteractiveRequestPlanCache {
                key,
                plan: plan.clone(),
            });
            plan
        };

        plan.pages().iter().map(|page| page.page).collect()
    }

    fn page_display_held(&self, page: u32) -> bool {
        self.active_display_pages().contains(&page) || self.visible_pages().contains(&page)
    }

    fn promote_or_touch_interactive_frame(&mut self, page: u32) {
        let requirement = self.display_requirement(page);
        if let Some(key) = self
            .interactive_bgra_cache
            .best_suitable_candidate(page, requirement)
        {
            let _ = self.interactive_bgra_cache.get(&key);
            return;
        }
        let Some((frames, signature, content_identity)) = self
            .background_bgra_cache
            .try_write()
            .ok()
            .and_then(|mut cache| cache.get_suitable_with_identity(page, requirement))
        else {
            return;
        };
        let key = BgraCacheKey {
            page,
            render_signature: signature,
        };
        let protected_pages = self
            .interactive_cache_candidate_pages()
            .into_iter()
            .collect::<HashSet<_>>();
        self.interactive_bgra_cache.set_max_bytes_with_context(
            self.l2_total_budget_bytes,
            self.requested_current,
            &protected_pages,
        );
        let inserted = self.interactive_bgra_cache.insert_with_context(
            key,
            frames,
            "bg-promote",
            content_identity,
            self.requested_current,
            &protected_pages,
        );
        if inserted.inserted_survived {
            self.bump_page_revision(page);
            self.refresh_ready_page(page);
        }
    }

    fn best_frame_signature_in_cache(
        cache: &BgraPageCache,
        page: u32,
        requirement: DisplayRequirement,
    ) -> Option<PageRenderSignatureKey> {
        cache.best_suitable_candidate(page, requirement)
    }

    fn has_suitable_bgra_cache_frame(&self, page: u32) -> bool {
        self.probe_suitable_bgra_cache_frame(page).unwrap_or(false)
    }

    fn probe_suitable_bgra_cache_frame(&self, page: u32) -> Result<bool, L2ReadyUnavailable> {
        let requirement = self.display_requirement(page);
        if Self::best_frame_signature_in_cache(&self.interactive_bgra_cache, page, requirement)
            .is_some()
        {
            return Ok(true);
        }
        match self.background_bgra_cache.try_read() {
            Ok(cache) => {
                Ok(Self::best_frame_signature_in_cache(&cache, page, requirement).is_some())
            }
            Err(TryLockError::WouldBlock) => Err(L2ReadyUnavailable::Busy),
            Err(TryLockError::Poisoned(_)) => Err(L2ReadyUnavailable::Failed),
        }
    }

    fn has_suitable_interactive_bgra_cache_frame(&self, page: u32) -> bool {
        !self.is_animated_page(page) && self.has_suitable_bgra_cache_frame(page)
    }

    fn best_frame_signature(&self, page: u32) -> Option<PageRenderSignatureKey> {
        let requirement = self.display_requirement(page);
        let interactive =
            Self::best_frame_signature_in_cache(&self.interactive_bgra_cache, page, requirement);
        let background = self
            .background_bgra_cache
            .try_read()
            .ok()
            .and_then(|cache| Self::best_frame_signature_in_cache(&cache, page, requirement));
        interactive.or(background).or_else(|| {
            self.page_display_held(page)
                .then(|| {
                    self.ready_signatures.get(&page).copied().filter(|key| {
                        key.page == page && key.render_signature.is_suitable_for(requirement)
                    })
                })
                .flatten()
        })
    }

    pub fn display_frames(&self, page: u32) -> Option<Arc<Vec<FrameData>>> {
        let key = self
            .best_frame_signature(page)
            .or_else(|| self.last_visible_frame_signature(page))?;
        self.frame_for_signature(key)
    }

    pub fn display_frame_signature(&self, page: u32) -> Option<PageRenderSignatureKey> {
        self.best_frame_signature(page)
            .or_else(|| self.last_visible_frame_signature(page))
            .or_else(|| {
                (self.animations.contains_key(&page) || self.ready_animations.contains_key(&page))
                    .then(|| {
                        let request = self.make_request(page, true);
                        PageRenderSignatureKey {
                            page,
                            render_signature: RenderSignature::from_decode_request(
                                request.quality,
                                request.display_w,
                                request.display_h,
                                request.max_tex_side,
                                request.full_equivalent_w,
                            ),
                        }
                    })
            })
    }

    fn last_visible_frame_signature(&self, page: u32) -> Option<PageRenderSignatureKey> {
        (self.displayed_current.is_some() && self.visible_pages().contains(&page))
            .then(|| self.ready_signatures.get(&page).copied())
            .flatten()
            .filter(|key| key.page == page)
    }

    pub fn has_display_frame(&self, page: u32) -> bool {
        self.best_frame_signature(page).is_some()
    }

    pub fn frame_for_signature(&self, key: PageRenderSignatureKey) -> Option<Arc<Vec<FrameData>>> {
        self.background_bgra_cache
            .try_read()
            .ok()
            .and_then(|cache| cache.peek_exact(&key))
            .or_else(|| self.interactive_bgra_cache.peek_exact(&key))
            .map(|(frames, _)| frames)
            .or_else(|| self.held_display_frame_for_signature(key))
    }

    fn held_display_frame_for_signature(
        &self,
        key: PageRenderSignatureKey,
    ) -> Option<Arc<Vec<FrameData>>> {
        if self.page_display_held(key.page) && self.ready_signatures.get(&key.page) == Some(&key) {
            return self.ready.get(&key.page).cloned();
        }
        None
    }

    pub(super) fn visible_static_source(
        &self,
        page: u32,
        requirement: DisplayRequirement,
    ) -> Result<Option<VisibleStaticSource>, L2ReadyUnavailable> {
        let interactive =
            Self::best_frame_signature_in_cache(&self.interactive_bgra_cache, page, requirement);
        let background = self.background_bgra_cache.try_read();
        let mut busy = false;
        if let Ok(cache) = &background {
            let key = interactive
                .or_else(|| Self::best_frame_signature_in_cache(cache, page, requirement));
            if let Some(key) = key
                && let Some((frames, _)) = cache.peek_exact(&key)
            {
                return Ok(Some(VisibleStaticSource {
                    key,
                    frames,
                    content_revision: cache.content_revision(&key),
                }));
            }
        } else if matches!(background, Err(TryLockError::WouldBlock)) {
            busy = true;
        }
        if let Some(key) = interactive
            && let Some((frames, _)) = self.interactive_bgra_cache.peek_exact(&key)
        {
            return Ok(Some(VisibleStaticSource {
                key,
                frames,
                content_revision: self.interactive_bgra_cache.content_revision(&key),
            }));
        }
        if let Some(key) = self.ready_signatures.get(&page).copied()
            && key.render_signature.is_suitable_for(requirement)
            && let Some(frames) = self.held_display_frame_for_signature(key)
        {
            return Ok(Some(VisibleStaticSource {
                key,
                frames,
                content_revision: None,
            }));
        }
        if busy {
            Err(L2ReadyUnavailable::Busy)
        } else {
            Ok(None)
        }
    }

    pub(super) fn l2_ready_revision(&self) -> Option<u64> {
        // The L2 plan generation includes navigation inputs. Its Ready
        // pixels belong to the book/document; consumers check the actual
        // cache revision and each page's render signature independently.
        (!self.l2_status.failed
            && self.l2_status.document_generation == self.generation
            && self.l2_status.book_id.as_ref()
                == Some(&crate::domain::archive::BookId::from_path(&self.path)))
        .then_some(self.l2_status.cache_revision)
    }

    fn read_l2_ready<T>(
        &self,
        revision: u64,
        read: impl FnOnce(&BgraPageCache) -> Option<T>,
    ) -> Result<T, L2ReadyUnavailable> {
        let cache = self
            .background_bgra_cache
            .try_read()
            .map_err(|error| match error {
                TryLockError::WouldBlock => L2ReadyUnavailable::Busy,
                TryLockError::Poisoned(_) => L2ReadyUnavailable::Failed,
            })?;
        if cache.mutation_revision() != revision {
            return Err(L2ReadyUnavailable::Changed);
        }
        read(&cache).ok_or(L2ReadyUnavailable::Failed)
    }

    pub(super) fn l2_ready_snapshots(
        &self,
        revision: u64,
    ) -> Result<
        Vec<crate::domain::viewer_policy::gpu_warmup::BgraReadyEntrySnapshot>,
        L2ReadyUnavailable,
    > {
        self.read_l2_ready(revision, |cache| Some(cache.ready_entry_snapshots()))
    }

    pub(super) fn l2_ready_frame(
        &self,
        revision: u64,
        key: PageRenderSignatureKey,
    ) -> Result<Arc<Vec<FrameData>>, L2ReadyUnavailable> {
        self.read_l2_ready(revision, |cache| {
            cache.peek_exact(&key).map(|(frames, _)| frames)
        })
    }

    pub(super) fn l2_ready_has_revision(
        &self,
        cache_revision: u64,
        key: PageRenderSignatureKey,
        content_revision: u64,
    ) -> Result<bool, L2ReadyUnavailable> {
        self.read_l2_ready(cache_revision, |cache| {
            Some(cache.content_revision(&key) == Some(content_revision))
        })
    }

    pub(super) fn wake_after_l2_write(&self) {
        self.l2_manager.wake_after_cache_write();
    }

    pub fn desired_future_pages(
        &self,
        anchor: u32,
        visible_pages: &[u32],
        visible_end: u32,
    ) -> Vec<u32> {
        let desired = desired_gpu_warmup_sequence(anchor, self.page_count, visible_pages.to_vec());
        // GPU warmup is strictly forward from the visible range. Earlier pages
        // belong to the separate History cache, including at the final page.
        desired
            .into_iter()
            .filter(|page| *page > visible_end)
            .collect()
    }

    fn insert_frame_signature(
        &mut self,
        page: u32,
        signature: RenderSignature,
        frames: Arc<Vec<FrameData>>,
        content_identity: BgraContentIdentity,
    ) {
        let key = BgraCacheKey {
            page,
            render_signature: signature,
        };
        let protected_pages = self
            .interactive_cache_candidate_pages()
            .into_iter()
            .collect::<HashSet<_>>();
        self.interactive_bgra_cache.set_max_bytes_with_context(
            self.l2_total_budget_bytes,
            self.requested_current,
            &protected_pages,
        );
        let _ = self.interactive_bgra_cache.insert_with_context(
            key,
            Arc::clone(&frames),
            "interactive",
            content_identity,
            self.requested_current,
            &protected_pages,
        );
        self.ready.insert(page, frames);
        self.ready_signatures.insert(page, key);
        self.bump_page_revision(page);
        self.refresh_ready_page(page);
    }

    fn refresh_ready_page(&mut self, page: u32) {
        if let Some(key) = self.best_frame_signature(page) {
            if let Some(frames) = self.frame_for_signature(key) {
                self.ready.insert(page, frames);
                self.ready_signatures.insert(page, key);
            }
        } else if !self.page_display_held(page) {
            self.ready.remove(&page);
            self.ready_signatures.remove(&page);
        }
    }

    pub fn initial_load_pending(&self) -> bool {
        self.initial_load_pending
    }

    pub fn has_committed_display(&self) -> bool {
        self.reading_session.displayed_any_page
    }

    pub fn apply_start_page_before_initial_load(&mut self, start_page: Option<u32>) -> bool {
        let Some(start_page) = start_page else {
            return false;
        };
        if !self.initial_load_pending {
            return false;
        }

        self.current = start_page;
        self.displayed_current = Some(start_page);
        self.requested_current = start_page;
        self.prefetch_anchor_view = start_page;
        self.interactive_request_plan_cache = None;
        true
    }

    pub fn start_initial_load(&mut self, gpu_cache_hits: &[u32]) -> bool {
        self.start_initial_load_with_image_generation_hits(gpu_cache_hits, &[])
    }

    pub fn start_initial_load_with_image_generation_hits(
        &mut self,
        gpu_cache_hits: &[u32],
        image_generation_hits: &[u32],
    ) -> bool {
        if !self.initial_load_pending {
            return false;
        }
        self.initial_load_pending = false;
        self.requested_current = self.current;
        self.enqueue_visible_and_neighbors_with_image_generation_hits(
            gpu_cache_hits,
            image_generation_hits,
        );

        true
    }

    pub fn enqueue_visible_and_neighbors(&mut self) {
        self.enqueue_visible_and_neighbors_with_gpu_cache_hits(&[]);
    }

    pub fn enqueue_visible_and_neighbors_with_gpu_cache_hits(&mut self, gpu_cache_hits: &[u32]) {
        self.enqueue_visible_and_neighbors_with_image_generation_hits(gpu_cache_hits, &[]);
    }

    /// Returns whether a visible side deferred Decode until the cache-write wake.
    pub fn enqueue_visible_and_neighbors_with_image_generation_hits(
        &mut self,
        gpu_cache_hits: &[u32],
        image_generation_hits: &[u32],
    ) -> bool {
        if self.initial_load_pending {
            return false;
        }
        let waiting_for_l2 = if self.pending_interactive_group.is_none() {
            self.prefetch_anchor_view = self.requested_current;
            self.enqueue_interactive(
                self.requested_current,
                gpu_cache_hits,
                image_generation_hits,
            )
        } else {
            false
        };
        self.prune();
        self.refresh_background_streaming();
        self.dispatch_spad_requests();
        waiting_for_l2
    }

    fn enqueue_interactive(
        &mut self,
        page: u32,
        gpu_cache_hits: &[u32],
        image_generation_hits: &[u32],
    ) -> bool {
        if self.pending_interactive_group.is_some() {
            return false;
        }
        let (page_left, page_right) = display_pages_for_physical_page(
            page,
            self.page_count,
            &self.spread_setting,
            self.cover_blank,
            self.auto_plan.as_deref(),
        );
        let request_pages = [page_left, page_right]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        if request_pages.is_empty() {
            return false;
        }
        if request_pages
            .iter()
            .all(|request_page| gpu_cache_hits.contains(request_page))
        {
            return false;
        }
        if request_pages.iter().all(|request_page| {
            gpu_cache_hits.contains(request_page) || image_generation_hits.contains(request_page)
        }) {
            return false;
        }
        if let (Some(left), Some(right)) = (page_left, page_right) {
            if gpu_cache_hits.contains(&left)
                && self.has_suitable_interactive_bgra_cache_frame(right)
            {
                self.promote_or_touch_interactive_frame(right);

                return false;
            }
            if gpu_cache_hits.contains(&right)
                && self.has_suitable_interactive_bgra_cache_frame(left)
            {
                self.promote_or_touch_interactive_frame(left);

                return false;
            }
        }
        for request_page in &request_pages {
            if self.has_suitable_interactive_bgra_cache_frame(*request_page) {
                self.promote_or_touch_interactive_frame(*request_page);
            }
        }
        let mut waiting_for_l2 = false;
        let request_sides = [page_left, page_right]
            .into_iter()
            .enumerate()
            .filter_map(|(side, request_page)| {
                request_page
                    .filter(|page| {
                        if gpu_cache_hits.contains(page)
                            || image_generation_hits.contains(page)
                            || self.errors.contains_key(page)
                        {
                            return false;
                        }
                        let observed = if self.is_animated_page(*page) {
                            Ok(false)
                        } else {
                            self.probe_suitable_bgra_cache_frame(*page)
                        };
                        match observed {
                            Ok(true) => false,
                            Err(L2ReadyUnavailable::Busy) => {
                                waiting_for_l2 = true;
                                false
                            }
                            Ok(false)
                            | Err(L2ReadyUnavailable::Failed | L2ReadyUnavailable::Changed) => true,
                        }
                    })
                    .map(|page| (side, page))
            })
            .collect::<Vec<_>>();

        if waiting_for_l2 {
            self.wake_after_l2_write();
        }

        let waits_for_decode = request_sides.iter().any(|(_, request_page)| {
            self.interactive_inflight_even_page == Some(*request_page)
                || self.interactive_inflight_odd_page == Some(*request_page)
        });
        if request_sides.is_empty() || waits_for_decode {
            return waiting_for_l2;
        }
        let request = self.make_interactive_view_request(page, true);
        self.interactive_generation = self.interactive_generation.saturating_add(1);
        let generation = self.interactive_generation;
        let group_id = self.display_request_nav_id;
        let mut left_request_id = None;
        let mut right_request_id = None;
        for (side, request_page) in &request_sides {
            let side = *side;
            let request_page = *request_page;
            let mut page_request = request.clone();
            page_request.page_left = Some(request_page);
            page_request.page_right = None;
            let request_id = self.loader.send_request(page_request);
            self.requests.insert(request_id, request_page);

            if side == 0 {
                left_request_id = Some(request_id);
            } else {
                right_request_id = Some(request_id);
            }
            tracing::trace!(
                "[interactive-page-enqueue] group_id={} generation={} request_id={} page={} side={} worker={} nav_id={}",
                group_id,
                generation,
                request_id,
                request_page,
                if side == 0 { "left" } else { "right" },
                if request_page % 2 == 0 {
                    "interactive-even"
                } else {
                    "interactive-odd"
                },
                self.active_nav_id,
            );
        }
        self.interactive_inflight_even_page = request_sides
            .iter()
            .map(|(_, page)| *page)
            .find(|page| page % 2 == 0);
        self.interactive_inflight_odd_page = request_sides
            .iter()
            .map(|(_, page)| *page)
            .find(|page| page % 2 == 1);
        self.pending_interactive_group = Some(InteractivePendingGroup {
            group_id,
            generation,
            page_left: left_request_id.and(page_left),
            page_right: right_request_id.and(page_right),
            left_request_id,
            right_request_id,
            left_page_revision: page_left.map(|page| self.page_revision(page)),
            right_page_revision: page_right.map(|page| self.page_revision(page)),
            left_result: None,
            right_result: None,
        });
        waiting_for_l2
    }

    pub(super) fn retire_interactive_decode_page(&mut self, page: u32) {
        let Some(group) = self.pending_interactive_group.as_mut() else {
            return;
        };
        let request_id = if group.page_left == Some(page) {
            group.page_left = None;
            group.left_result = None;
            group.left_request_id.take()
        } else if group.page_right == Some(page) {
            group.page_right = None;
            group.right_result = None;
            group.right_request_id.take()
        } else {
            return;
        };
        if let Some(id) = request_id {
            self.requests.remove(&id);
            self.clear_interactive_inflight_page(Some(page));
        }
        if self
            .pending_interactive_group
            .as_ref()
            .is_some_and(|group| {
                group.left_request_id.is_none() && group.right_request_id.is_none()
            })
        {
            self.pending_interactive_group = None;
            self.refresh_background_streaming();
        }
    }

    fn clear_interactive_inflight_page(&mut self, page: Option<u32>) {
        self.interactive_inflight_even_page = self
            .interactive_inflight_even_page
            .filter(|p| Some(*p) != page);
        self.interactive_inflight_odd_page = self
            .interactive_inflight_odd_page
            .filter(|p| Some(*p) != page);
    }

    fn buffer_interactive_result(&mut self, result: ViewerResult) -> bool {
        let Some(group) = self.pending_interactive_group.as_mut() else {
            return false;
        };
        if group.generation != self.interactive_generation {
            tracing::trace!(
                "[interactive-group-drop] reason=generation req={} nav_id={} group_id={} result_generation={} current_generation={}",
                result.request_id,
                result.nav_id,
                group.group_id,
                group.generation,
                self.interactive_generation
            );
            return false;
        }

        let page;
        if group.left_request_id == Some(result.request_id) {
            page = group.page_left;
            tracing::trace!(
                "[interactive-page-done] group_id={} generation={} request_id={} page={:?} side=left decode_ms={} worker={}",
                group.group_id,
                group.generation,
                result.request_id,
                page,
                result.decode_ms,
                result.worker
            );
            group.left_result = Some(result);
        } else if group.right_request_id == Some(result.request_id) {
            page = group.page_right;
            tracing::trace!(
                "[interactive-page-done] group_id={} generation={} request_id={} page={:?} side=right decode_ms={} worker={}",
                group.group_id,
                group.generation,
                result.request_id,
                page,
                result.decode_ms,
                result.worker
            );
            group.right_result = Some(result);
        } else {
            tracing::trace!(
                "[interactive-group-drop] reason=group_id req={} nav_id={} group_id={}",
                result.request_id,
                result.nav_id,
                group.group_id
            );
            return false;
        }

        self.clear_interactive_inflight_page(page);
        true
    }

    fn take_interactive_results(
        &mut self,
        deferred_pages: &[u32],
    ) -> Option<(ViewerResult, [Option<u32>; 2])> {
        let revisions = &self.page_revisions;
        let group = self.pending_interactive_group.as_mut()?;
        let left_done = group.left_request_id.is_none() || group.left_result.is_some();
        let right_done = group.right_request_id.is_none() || group.right_result.is_some();
        if !left_done
            || !right_done
            || [group.page_left, group.page_right]
                .into_iter()
                .flatten()
                .any(|page| deferred_pages.contains(&page))
        {
            return None;
        }

        let left_decode_ms = group.left_result.as_ref().map(|v| v.decode_ms).unwrap_or(0);
        let right_decode_ms = group
            .right_result
            .as_ref()
            .map(|v| v.decode_ms)
            .unwrap_or(0);
        let take_current = |result: Option<ViewerResult>,
                            page: Option<u32>,
                            revision: Option<u64>| {
            result.filter(|result| {
                if result.cancelled {
                    return false;
                }
                let current = page.map(|page| revisions.get(&page).copied().unwrap_or_default());
                current == revision && result.page_left.or(result.page_right) == page
            })
        };
        let left = take_current(
            group.left_result.take(),
            group.page_left,
            group.left_page_revision,
        );
        let right = take_current(
            group.right_result.take(),
            group.page_right,
            group.right_page_revision,
        );
        let failed_pages = [
            group
                .page_left
                .filter(|_| left.as_ref().is_some_and(|result| result.error.is_some())),
            group
                .page_right
                .filter(|_| right.as_ref().is_some_and(|result| result.error.is_some())),
        ];
        let merged = match (left, right) {
            (Some(mut l), Some(r)) => {
                if l.right.is_none() {
                    l.right = r.left;
                    l.right_content_identity = r.left_content_identity;
                    l.right_is_animation_ready = r.left_is_animation_ready;
                    l.right_orig_w = r.left_orig_w;
                    l.right_orig_h = r.left_orig_h;
                    l.right_is_animation_stream = r.left_is_animation_stream;
                    l.right_stream_exhausted = r.left_stream_exhausted;
                }
                l.error = l.error.or(r.error);
                l.decode_ms = l.decode_ms.saturating_add(r.decode_ms);
                l.queue_wait_ms = l.queue_wait_ms.max(r.queue_wait_ms);
                l.page_left = group.page_left;
                l.page_right = group.page_right;
                l
            }
            (Some(mut l), None) => {
                l.page_left = group.page_left;
                l.page_right = group.page_right;
                l
            }
            (None, Some(mut r)) => {
                let right_frames = r.left.take();
                let right_orig_w = r.left_orig_w;
                let right_orig_h = r.left_orig_h;
                let right_is_animation_stream = r.left_is_animation_stream;
                let right_stream_exhausted = r.left_stream_exhausted;
                r.left_orig_w = 0;
                r.left_orig_h = 0;
                r.left_is_animation_stream = false;
                r.left_stream_exhausted = false;
                r.right = right_frames;
                r.right_content_identity = r.left_content_identity.take();
                r.right_is_animation_ready = r.left_is_animation_ready;
                r.left_is_animation_ready = false;
                r.right_orig_w = right_orig_w;
                r.right_orig_h = right_orig_h;
                r.right_is_animation_stream = right_is_animation_stream;
                r.right_stream_exhausted = right_stream_exhausted;
                r.page_left = group.page_left;
                r.page_right = group.page_right;
                r
            }
            (None, None) => {
                self.pending_interactive_group = None;
                return None;
            }
        };
        tracing::trace!(
            "[interactive-group-commit] group_id={} generation={} nav_id={} left_decode_ms={} right_decode_ms={} total_decode_ms={}",
            group.group_id,
            group.generation,
            merged.nav_id,
            left_decode_ms,
            right_decode_ms,
            merged.decode_ms
        );

        self.pending_interactive_group = None;
        Some((merged, failed_pages))
    }

    fn background_cache_bytes(&self) -> usize {
        self.background_bgra_cache
            .try_read()
            .map(|cache| cache.current_bytes())
            .unwrap_or_default()
    }

    pub(super) fn refresh_background_streaming(&mut self) {
        if self.viewport_reconcile_pending {
            return;
        }
        let snapshot = self.worker_manager_snapshot();
        self.l2_manager.update_state(snapshot);
    }

    fn l2_status_is_current(&self) -> bool {
        self.l2_status.generation
            == self.worker_manager_generation(self.active_animation_stream_view)
            && self.l2_status.document_generation == self.generation
            && self.l2_status.book_id.as_ref()
                == Some(&crate::domain::archive::BookId::from_path(&self.path))
    }

    fn worker_manager_generation(&self, active_animation_view: Option<u32>) -> u64 {
        use std::hash::{Hash, Hasher};

        let mut hasher = xxhash_rust::xxh3::Xxh3Default::new();
        crate::domain::archive::BookId::from_path(&self.path).hash(&mut hasher);
        self.page_count.hash(&mut hasher);
        self.active_nav_id.hash(&mut hasher);
        self.generation.hash(&mut hasher);
        self.l2_budget_bytes.hash(&mut hasher);
        match self.spread_setting {
            SpreadMode::Auto => 0u8,
            SpreadMode::Single => 1u8,
            SpreadMode::Spread => 2u8,
        }
        .hash(&mut hasher);
        self.cover_blank.hash(&mut hasher);
        self.quality.hash(&mut hasher);
        self.requested_current.hash(&mut hasher);
        self.visible_current().hash(&mut hasher);
        self.current.hash(&mut hasher);
        self.pending_interactive_group.is_some().hash(&mut hasher);
        match self.navigation_mode {
            NavigationMode::Sequential => 0u8,
            NavigationMode::FollowLatest => 1u8,
        }
        .hash(&mut hasher);
        self.prefetch_dir.hash(&mut hasher);
        self.prefetch_anchor_view.hash(&mut hasher);
        self.full_equivalent_viewport.0.hash(&mut hasher);
        self.full_equivalent_viewport.1.hash(&mut hasher);
        self.max_texture_side.hash(&mut hasher);
        self.loader.background_worker_count.hash(&mut hasher);
        let configured_l2_max_mb = self
            .l2_total_budget_bytes
            .saturating_add(1024 * 1024 - 1)
            .checked_div(1024 * 1024)
            .unwrap_or_default()
            .min(u16::MAX as usize) as u16;
        configured_l2_max_mb.hash(&mut hasher);
        self.spad_ram_ratio_percent.hash(&mut hasher);
        active_animation_view.hash(&mut hasher);
        self.animation_stream_request_ids.hash(&mut hasher);
        self.animation_stream_request_kinds.hash(&mut hasher);
        hasher.finish()
    }

    fn worker_manager_snapshot(&self) -> ViewerWorkerManagerSnapshot {
        let visible = self.visible_pages();
        let active_animation_stream_view = self.active_animation_stream_view;
        let animation_stream_request_in_flight = self
            .animation_stream_request_ids
            .iter()
            .any(Option::is_some);
        let full_equivalent_area = self.full_equivalent_viewport;
        ViewerWorkerManagerSnapshot {
            generation: self.worker_manager_generation(active_animation_stream_view),
            document_generation: self.generation,
            book_id: crate::domain::archive::BookId::from_path(&self.path),
            book_path: Arc::from(self.path.as_path()),
            page_count: self.page_count,
            spread_setting: self.spread_setting.clone(),
            cover_blank: self.cover_blank,
            quality: self.quality,
            auto_spread_plan: self.auto_plan.clone(),
            requested_page: self.requested_current,
            displayed_page: self.visible_current(),
            target_page: self.current,
            visible_page_first: visible.first().copied(),
            visible_page_second: visible.get(1).copied(),
            loading: self.pending_interactive_group.is_some(),
            nav_mode_follow_latest: self.navigation_mode_follow_latest(),
            prefetch_dir: self.prefetch_dir,
            max_tex_side: self.max_texture_side,
            full_equivalent_area_w: full_equivalent_area.0,
            full_equivalent_area_h: full_equivalent_area.1,
            background_worker_count: self.loader.background_worker_count,
            bgra_cache_max_mb: self
                .l2_budget_bytes
                .saturating_add(1024 * 1024 - 1)
                .checked_div(1024 * 1024)
                .unwrap_or_default()
                .min(u16::MAX as usize) as u16,
            active_animation_stream_view,
            animation_stream_request_in_flight,
        }
    }

    fn spad_dispatch_scope(&self) -> Result<SpadDispatchScope, &'static str> {
        if self.viewport_reconcile_pending
            || !self.spad_display_stable
            || self.display_pending()
            || self.displayed_current != Some(self.current)
        {
            return Err("waiting view");
        }
        if !self.l2_status_is_current() {
            return Err("waiting gen");
        }
        let l2_status = &self.l2_status;
        if l2_status.settled {
            return Ok(SpadDispatchScope::All);
        }
        let threshold = self
            .spad_early_start_threshold_percent
            .ok_or("waiting L2")?;
        let bytes_threshold_reached = l2_status.max_bytes > 0
            && l2_status.current_bytes.saturating_mul(100)
                >= l2_status.max_bytes.saturating_mul(threshold);
        let page_threshold_reached = self.page_map.as_ref().is_some_and(|page_map| {
            let page_count = page_map.page_count();
            page_count > 0
                && l2_status.cached_page_count.saturating_mul(100)
                    >= page_count.saturating_mul(threshold)
        });
        (bytes_threshold_reached || page_threshold_reached)
            .then_some(SpadDispatchScope::GuaranteedOnly)
            .ok_or("waiting L2")
    }

    fn dispatch_spad_requests(&mut self) {
        let Ok(scope) = self.spad_dispatch_scope() else {
            return;
        };
        let mut paths = self
            .spad_schedules
            .iter()
            .map(|((forward, path), _)| (*forward, path.clone()))
            .collect::<Vec<_>>();
        paths.sort_by_key(|(forward, path)| (!*forward, path.clone()));
        for (forward, path) in paths {
            self.dispatch_spad_for_path(forward, &path, scope);
        }
    }

    pub fn configure_spad_targets(
        &mut self,
        prev: Option<AdjacentBook>,
        next: Option<AdjacentBook>,
        prev_layout_settings: Option<SpadTargetLayoutSettings>,
        next_layout_settings: Option<SpadTargetLayoutSettings>,
        early_start_threshold_percent: Option<usize>,
    ) {
        self.spad_generation = self.spad_generation.saturating_add(1);
        let prev = prev.map(|book| {
            self.build_spad_target(
                book,
                prev_layout_settings.expect("previous SPAD target settings accompany its book"),
            )
        });
        let next = next.map(|book| {
            self.build_spad_target(
                book,
                next_layout_settings.expect("next SPAD target settings accompany its book"),
            )
        });
        self.spad_early_start_threshold_percent =
            early_start_threshold_percent.or(self.spad_early_start_threshold_percent);
        self.spad_schedules.clear();
        self.spad_adjacent_book_count =
            [prev.as_ref(), next.as_ref()].into_iter().flatten().count();
        let displayed_page = self.displayed_current.unwrap_or(self.current);
        let current_request = self.make_request(displayed_page, false);
        let budget_plan = self.build_spad_budget_plan(
            self.full_equivalent_viewport.0,
            self.full_equivalent_viewport.1,
            current_request.display_w,
            current_request.display_h,
            prev.as_ref(),
            next.as_ref(),
        );
        self.l2_budget_bytes = budget_plan
            .l2_effective_bytes
            .saturating_add(1024 * 1024 - 1)
            / (1024 * 1024)
            * (1024 * 1024);
        self.prune();
        for (target, forward) in [(prev, false), (next, true)] {
            let Some(target) = target else {
                continue;
            };
            let path = target.path.clone();
            let schedule_key = (forward, path.clone());
            if self.spad_schedules.contains_key(&schedule_key) {
                continue;
            }
            let (guaranteed_bytes, extra_budget_bytes, max_bytes) = if forward {
                (
                    budget_plan.next_guaranteed_bytes,
                    budget_plan.next_extra_budget_bytes,
                    budget_plan.next_total_budget_bytes,
                )
            } else {
                (
                    budget_plan.prev_guaranteed_bytes,
                    budget_plan.prev_extra_budget_bytes,
                    budget_plan.prev_total_budget_bytes,
                )
            };
            let schedule = SpadBookSchedule {
                target,
                scheduled_pages: Vec::new(),
                next_dispatch_index: 0,
                failed_pages: HashSet::new(),
                guaranteed_bytes,
                extra_budget_bytes,
                max_bytes,
                current_bytes: 0,
                ready_pages: BTreeMap::new(),
                exhausted: false,
                inflight: None,
            };

            self.spad_schedules.insert(schedule_key, schedule);
        }
        self.refresh_background_streaming();
        self.dispatch_spad_requests();
    }

    fn dispatch_spad_for_path(&mut self, forward: bool, path: &Path, scope: SpadDispatchScope) {
        let schedule_key = (forward, path.to_path_buf());
        if let Some(schedule) = self.spad_schedules.get_mut(&schedule_key)
            && schedule.current_bytes >= schedule.max_bytes
            && !schedule.exhausted
        {
            schedule.exhausted = true;
        }
        let dispatch = if let Some(schedule) = self.spad_schedules.get_mut(&schedule_key) {
            ensure_spad_scheduled_pages(schedule);
            advance_spad_cursor(schedule);
            if schedule.exhausted
                || schedule.inflight.is_some()
                || !spad_page_dispatch_allowed(scope, schedule.ready_pages.len())
            {
                None
            } else {
                schedule
                    .scheduled_pages
                    .get(schedule.next_dispatch_index)
                    .map(|&page| {
                        (
                            schedule.target.clone(),
                            forward,
                            self.spad_session_id,
                            self.spad_generation,
                            page,
                        )
                    })
            }
        } else {
            None
        };
        let Some((target, forward, session, generation, page)) = dispatch else {
            return;
        };
        let displayed_page = self.displayed_current.unwrap_or(self.current);
        let current_request = self.make_request(displayed_page, false);
        let decode_target = self.resolve_spad_decode_target(
            target.layout_hint,
            self.full_equivalent_viewport.0,
            self.full_equivalent_viewport.1,
            current_request.display_w,
            current_request.display_h,
            self.page_uses_pair_decode(displayed_page),
        );
        let display_w = decode_target.decode_w;
        let display_h = decode_target.decode_h;
        tracing::trace!(
            source = decode_target.source.as_str(),
            effective_spread = decode_target.effective_spread,
            decode_w = display_w,
            decode_h = display_h,
            expected_two_page_bgra_bytes = decode_target.two_page_bgra_bytes,
            target_budget_bytes = self
                .spad_schedules
                .get(&schedule_key)
                .map_or(0, |schedule| schedule.max_bytes),
            "spad.dispatch.decode_size"
        );
        let render_signature = PageRenderSignatureKey {
            page,
            render_signature: RenderSignature::from_decode_request(
                target.quality,
                display_w,
                display_h,
                self.max_texture_side,
                self.full_equivalent_viewport.0,
            ),
        };
        let request = ViewerLoadRequest {
            path: Arc::from(path),
            view_idx: page,
            page_left: Some(page),
            page_right: None,
            display_w,
            display_h,
            full_equivalent_w: self.full_equivalent_viewport.0,
            quality: target.quality,
            max_tex_side: self.max_texture_side,
            frame_cache_cap: crate::infra::worker::viewer_loader::frame_cache_cap_from_worker_count(
                self.loader.background_worker_count,
            ),
            nav_id: self.active_nav_id,
            interactive: false,
        };
        let request_id = if forward {
            self.loader.send_spad_next_request(request)
        } else {
            self.loader.send_spad_prev_request(request)
        };

        if let Some(schedule) = self.spad_schedules.get_mut(&schedule_key) {
            schedule.inflight = Some(SpadRequest {
                request_id,
                path: path.to_path_buf(),
                page,
                session,
                generation,
                forward,
                render_signature,
            });
        }
    }

    fn drain_spad(&mut self) -> bool {
        let mut handled = false;
        let mut target_extent_changed = false;
        let mut results = Vec::new();
        while let Some(result) = self.loader.try_recv_spad_next() {
            handled = true;
            results.push((true, result));
        }
        while let Some(result) = self.loader.try_recv_spad_prev() {
            handled = true;
            results.push((false, result));
        }
        for (from_next, result) in results {
            let Some(request) = self.spad_schedules.values().find_map(|schedule| {
                schedule
                    .inflight
                    .as_ref()
                    .filter(|request| request.request_id == result.request_id)
                    .cloned()
            }) else {
                tracing::debug!(
                    "[spad-drop] reason=no_inflight side={} request_id={} page={}",
                    if from_next { "next" } else { "prev" },
                    result.request_id,
                    result.page_left.unwrap_or(result.view_idx)
                );
                continue;
            };

            let schedule_key = (request.forward, request.path.clone());
            if request.forward != from_next {
                tracing::debug!(
                    "[spad-drop] reason=side expected={} received={} request_id={} page={}",
                    if request.forward { "next" } else { "prev" },
                    if from_next { "next" } else { "prev" },
                    result.request_id,
                    request.page
                );
                continue;
            }
            if request.session != self.spad_session_id || request.generation != self.spad_generation
            {
                tracing::debug!(
                    "[spad-drop] reason=generation side={} request_id={} page={} result_session={} current_session={} result_generation={} current_generation={}",
                    if request.forward { "next" } else { "prev" },
                    result.request_id,
                    request.page,
                    request.session,
                    self.spad_session_id,
                    request.generation,
                    self.spad_generation
                );
                continue;
            }
            let Some(schedule) = self.spad_schedules.get(&schedule_key) else {
                tracing::debug!(
                    "[spad-drop] reason=target_missing side={} request_id={} page={}",
                    if request.forward { "next" } else { "prev" },
                    result.request_id,
                    request.page
                );
                continue;
            };
            if schedule.target.path != request.path
                || !schedule
                    .inflight
                    .as_ref()
                    .is_some_and(|inflight| inflight.request_id == result.request_id)
            {
                tracing::debug!(
                    "[spad-drop] reason=target_mismatch side={} request_id={} page={}",
                    if request.forward { "next" } else { "prev" },
                    result.request_id,
                    request.page
                );
                continue;
            }

            if let Some(schedule) = self.spad_schedules.get_mut(&schedule_key)
                && schedule.target.path == request.path
                && schedule
                    .inflight
                    .as_ref()
                    .is_some_and(|inflight| inflight.request_id == result.request_id)
            {
                schedule.inflight = None;
                // A correlated result may establish the target extent even when
                // its payload is cancelled, stale, or otherwise unusable.
                if result.page_count > 0 && schedule.target.page_count != Some(result.page_count) {
                    target_extent_changed = true;
                    schedule.target.page_count = Some(result.page_count);
                    schedule.scheduled_pages.clear();
                    schedule.next_dispatch_index = 0;
                    ensure_spad_scheduled_pages(schedule);
                    let scheduled = schedule
                        .scheduled_pages
                        .iter()
                        .copied()
                        .collect::<HashSet<_>>();
                    schedule
                        .ready_pages
                        .retain(|page, _| scheduled.contains(page));
                    schedule
                        .failed_pages
                        .retain(|page| scheduled.contains(page));
                    schedule.current_bytes = schedule
                        .ready_pages
                        .values()
                        .filter_map(|ready| BgraPageCache::static_bgra_bytes(&ready.frames))
                        .sum();
                    schedule.exhausted = schedule.current_bytes >= schedule.max_bytes;
                }
                let signature = RenderSignature::from_decode_request(
                    result.request_quality,
                    result.request_display_w,
                    result.request_display_h,
                    result.request_max_tex_side,
                    result.request_full_equivalent_w,
                );
                if result.cancelled
                    || result.page_left != Some(request.page)
                    || signature != request.render_signature.render_signature
                {
                    let reason = if result.cancelled {
                        "cancelled"
                    } else if result.page_left != Some(request.page) {
                        "page_mismatch"
                    } else {
                        "render_signature_mismatch"
                    };
                    tracing::debug!(
                        "[spad-failed] reason={} side={} request_id={} page={}",
                        reason,
                        if request.forward { "next" } else { "prev" },
                        result.request_id,
                        request.page
                    );
                    mark_spad_page_failed(schedule, request.page);
                    continue;
                }
                if schedule
                    .target
                    .page_count
                    .is_some_and(|count| request.page >= count)
                {
                    tracing::debug!(
                        "[spad-failed] reason=out_of_range side={} request_id={} page={} page_count={}",
                        if request.forward { "next" } else { "prev" },
                        result.request_id,
                        request.page,
                        schedule.target.page_count.unwrap_or_default()
                    );
                    mark_spad_page_failed(schedule, request.page);
                    continue;
                }
                if result.error.is_some() {
                    tracing::debug!(
                        "[spad-failed] reason=decode_error side={} request_id={} page={} error={}",
                        if request.forward { "next" } else { "prev" },
                        result.request_id,
                        request.page,
                        result.error.as_deref().unwrap_or_default()
                    );
                    mark_spad_page_failed(schedule, request.page);
                    continue;
                }
                // A smaller budget may have moved the cursor back to a higher-priority page.
                advance_spad_cursor(schedule);
                if schedule.scheduled_pages.get(schedule.next_dispatch_index) != Some(&request.page)
                    && !schedule.scheduled_pages.contains(&request.page)
                {
                    tracing::debug!(
                        "[spad-failed] reason=page_no_longer_scheduled side={} request_id={} page={}",
                        if request.forward { "next" } else { "prev" },
                        result.request_id,
                        request.page
                    );
                    mark_spad_page_failed(schedule, request.page);
                    continue;
                }
                // A budget change may have moved the cursor to a more
                // important page. Keep this valid completion as Ready.
                let frames = result.left.filter(|_| !result.left_is_animation_stream);
                if let Some(frames) = frames {
                    if let Some(bytes) = BgraPageCache::static_bgra_bytes(frames.as_ref()) {
                        if schedule.current_bytes.saturating_add(bytes) <= schedule.max_bytes {
                            let Some(content_revision) = result
                                .left_content_identity
                                .map(|identity| identity.revision)
                            else {
                                mark_spad_page_failed(schedule, request.page);
                                continue;
                            };
                            schedule.current_bytes = schedule.current_bytes.saturating_add(bytes);
                            schedule.ready_pages.insert(
                                request.page,
                                AdjacentPreloadPage {
                                    frames,
                                    is_animation_stream: false,
                                    render_signature: request.render_signature,
                                    content_revision,
                                },
                            );
                            schedule.failed_pages.remove(&request.page);
                            advance_spad_cursor(schedule);
                        } else {
                            // Capacity is a temporary stop, not a decode failure.
                            tracing::debug!(
                                "[spad-drop] reason=budget side={} request_id={} page={} bytes={} current={} max={}",
                                if request.forward { "next" } else { "prev" },
                                result.request_id,
                                request.page,
                                bytes,
                                schedule.current_bytes,
                                schedule.max_bytes
                            );
                            schedule.exhausted = true;
                        }
                    } else {
                        tracing::debug!(
                            "[spad-failed] reason=invalid_frame_bytes side={} request_id={} page={}",
                            if request.forward { "next" } else { "prev" },
                            result.request_id,
                            request.page
                        );
                        mark_spad_page_failed(schedule, request.page);
                    }
                } else {
                    tracing::debug!(
                        "[spad-failed] reason=missing_or_animated_frames side={} request_id={} page={}",
                        if request.forward { "next" } else { "prev" },
                        result.request_id,
                        request.page
                    );
                    mark_spad_page_failed(schedule, request.page);
                }
            }
        }
        if target_extent_changed {
            self.refresh_spad_budget_plan();
        }
        handled
    }

    pub(super) fn poll(&mut self) -> ViewerPollOutcome {
        let mut outcome = ViewerPollOutcome::default();
        let drain_limit = self.loader.background_worker_count.max(1);
        let pass_limit = self.loader.background_worker_count.max(1);
        let mut handled_interactive = false;
        let mut drained_interactive_result = false;
        for _ in 0..pass_limit {
            let mut drained = 0usize;
            while drained < drain_limit {
                let Some(result) = self.loader.try_recv_interactive() else {
                    break;
                };
                drained_interactive_result = true;
                let handled = self.accept_result(result, &mut outcome);

                handled_interactive |= handled;
                drained = drained.saturating_add(1);
            }
            if drained == 0 {
                break;
            }
        }
        if handled_interactive {
            outcome.changed = true;
        }
        if drained_interactive_result && !self.viewport_reconcile_pending {
            self.refresh_background_streaming();
        }
        while let Some(status) = self.l2_manager.try_recv_notification() {
            self.l2_status = status;
        }
        if let Some(wake_rx) = self.wake_rx.as_ref() {
            let _ = wake_rx.try_recv();
        }
        let spad_updated = self.drain_spad();
        outcome.changed |= spad_updated;
        outcome.requeue_visible |= spad_updated
            && (self.displayed_current.is_none() || self.displayed_current == Some(self.current));
        let cache_revision = self.l2_ready_revision();
        if let Some(revision) = cache_revision
            && revision != self.last_l2_cache_revision
        {
            let page_keys = match self.background_bgra_cache.try_read() {
                Ok(cache) if cache.mutation_revision() == revision => {
                    let mut page_keys = HashMap::<u32, HashMap<PageRenderSignatureKey, u64>>::new();
                    for entry in cache.ready_entry_snapshots() {
                        page_keys
                            .entry(entry.page)
                            .or_default()
                            .insert(entry.key, entry.content_revision);
                    }
                    Some(page_keys)
                }
                Ok(_) => None,
                Err(TryLockError::WouldBlock) => {
                    self.wake_after_l2_write();
                    None
                }
                Err(TryLockError::Poisoned(_)) => None,
            };

            if let Some(page_keys) = page_keys {
                let previous_page_keys = std::mem::replace(&mut self.l2_page_keys, page_keys);
                let changed_pages = previous_page_keys
                    .keys()
                    .chain(self.l2_page_keys.keys())
                    .copied()
                    .filter(|page| previous_page_keys.get(page) != self.l2_page_keys.get(page))
                    .collect::<HashSet<_>>();
                let content_changed_pages = changed_pages
                    .iter()
                    .copied()
                    .filter(|page| {
                        let Some(previous) = previous_page_keys.get(page) else {
                            return false;
                        };
                        let Some(current) = self.l2_page_keys.get(page) else {
                            return false;
                        };
                        previous.iter().any(|(key, previous_revision)| {
                            current.get(key).is_some_and(|current_revision| {
                                current_revision != previous_revision
                            })
                        })
                    })
                    .collect::<HashSet<_>>();
                for page in &content_changed_pages {
                    self.bump_page_revision(*page);
                }
                for page in &changed_pages {
                    self.refresh_ready_page(*page);
                }

                let visible_pages = self.active_display_pages();
                let latest_pages = self.display_pages();
                let latest_end = latest_pages.iter().copied().max().unwrap_or(self.current);
                let relevant_pages = visible_pages
                    .iter()
                    .copied()
                    .chain(self.visible_pages())
                    .chain(latest_pages.iter().copied())
                    .chain(self.desired_future_pages(self.current, &latest_pages, latest_end))
                    .collect::<HashSet<_>>();
                if changed_pages.iter().any(|page| {
                    relevant_pages.contains(page)
                        && self.l2_page_keys.get(page).is_some_and(|current| {
                            current.iter().any(|(key, revision)| {
                                previous_page_keys
                                    .get(page)
                                    .and_then(|previous| previous.get(key))
                                    != Some(revision)
                            })
                        })
                }) {
                    outcome.changed = true;
                }
                self.last_l2_cache_revision = revision;
            }
        }
        self.dispatch_spad_requests();

        outcome
    }

    pub fn take_wake_receiver(&mut self) -> Option<mpsc::Receiver<()>> {
        self.wake_rx.take()
    }

    pub(super) fn display_request_is_on_path(&self, result_page: u32) -> bool {
        if result_page == self.current {
            return true;
        }
        if self.navigation_mode != NavigationMode::FollowLatest {
            return false;
        }
        let displayed_page = self.displayed_current.unwrap_or(self.requested_current);
        let target_page = self.current;
        if target_page >= displayed_page {
            result_page >= displayed_page && result_page <= target_page
        } else {
            result_page <= displayed_page && result_page >= target_page
        }
    }

    fn adopt_page_count_if_empty(&mut self, page_count: u32) {
        if self.page_count != 0 || page_count == 0 {
            return;
        }

        self.page_count = page_count;
        let last_page = page_count.saturating_sub(1);
        self.current = self.current.min(last_page);
        self.displayed_current = self.displayed_current.map(|page| page.min(last_page));
        self.requested_current = self.requested_current.min(last_page);
        self.prefetch_anchor_view = self.prefetch_anchor_view.min(last_page);
        self.interactive_request_plan_cache = None;
    }

    fn prepare_cached_animation_restart(&mut self, page: u32) {
        if self.animations.contains_key(&page)
            || self.displayed_current != Some(self.current)
            || self.pending_interactive_group.is_some()
            || self.navigation_mode == NavigationMode::FollowLatest
            || self.current_view_has_error()
            || !self.visible_pages().contains(&page)
        {
            return;
        }

        let mut stream = AnimationStream::new(&[], false);
        stream.revision = self.page_revisions.get(&page).copied().unwrap_or_default();
        self.animations.insert(page, stream);
    }

    pub fn start_visible_animation_streams_if_inactive(&mut self) {
        if self.active_animation_stream_view.is_some() || !self.can_request_animation_streams() {
            return;
        }

        for page in self.visible_pages() {
            if !self.animated_pages.contains(&page) {
                continue;
            }
            self.prepare_cached_animation_restart(page);
            self.request_animation_stream(
                page,
                AnimationRequest::Start(AnimationStartMode::Replace),
            );
        }
    }

    pub fn display_revision(&self, page: u32) -> Option<(u64, u64)> {
        if page >= self.page_count {
            return None;
        }
        Some((
            self.page_revision(page),
            self.animation_revision(page).unwrap_or_default(),
        ))
    }

    pub(crate) fn frame_content_revision(&self, key: PageRenderSignatureKey) -> Option<u64> {
        let cache_key = BgraCacheKey {
            page: key.page,
            render_signature: key.render_signature,
        };
        self.background_bgra_cache
            .try_read()
            .ok()
            .and_then(|cache| cache.content_revision(&cache_key))
            .or_else(|| self.interactive_bgra_cache.content_revision(&cache_key))
    }

    fn current_display_signature(&self, page: u32) -> RenderSignature {
        let request = self.make_request(page, true);
        RenderSignature::from_decode_request(
            request.quality,
            request.display_w,
            request.display_h,
            request.max_tex_side,
            request.full_equivalent_w,
        )
    }

    pub fn page_revision(&self, page: u32) -> u64 {
        self.page_revisions.get(&page).copied().unwrap_or(0)
    }

    fn animation_decode_blocked(&self, page: u32) -> bool {
        self.animations.get(&page).is_some_and(|stream| {
            if stream.decode_failure.is_none() {
                return false;
            }
            let request = self.make_request(page, true);
            stream.decode_blocked(RenderSignature::from_decode_request(
                request.quality,
                request.display_w,
                request.display_h,
                request.max_tex_side,
                request.full_equivalent_w,
            ))
        })
    }

    pub fn animation_deadline(&self, page: u32, allow_stream_requests: bool) -> Option<Instant> {
        if let Some(animation) = self.ready_animations.get(&page) {
            return animation
                .frame(self.current_display_signature(page))
                .map(|_| animation.next_frame_at);
        }
        let stream = self.animations.get(&page)?;
        let frame_deadline = (stream.queued.len() > 1
            || (stream.exhausted && stream.loop_frames_remaining > 0))
            .then_some(stream.next_frame_at);
        if !allow_stream_requests || stream.fill_in_flight || self.animation_decode_blocked(page) {
            return frame_deadline;
        }
        let request_slot = self
            .visible_pages()
            .iter()
            .position(|visible_page| *visible_page == page);
        if request_slot.is_some_and(|slot| self.animation_stream_request_ids[slot].is_some()) {
            return frame_deadline;
        }
        let restart_stream = self.active_animation_stream_view != Some(self.visible_current());
        if stream
            .next_request(restart_stream, self.max_texture_side)
            .is_some()
            && let Some(retry_at) = stream.retry_at
        {
            return Some(frame_deadline.map_or(retry_at, |frame_at| frame_at.min(retry_at)));
        }
        frame_deadline
    }

    /// Advance playback independently of whether a stream request is eligible.
    pub fn advance_animation(
        &mut self,
        page: u32,
        now: Instant,
        allow_stream_requests: bool,
    ) -> Option<AnimationRequest> {
        let current_signature = self.current_display_signature(page);
        if let Some(animation) = self.ready_animations.get_mut(&page) {
            if animation.render_signature == current_signature {
                animation.tick(now);
            }
            return None;
        }
        let restart_stream = self.active_animation_stream_view != Some(self.visible_current());
        let allow_stream_requests = allow_stream_requests && !self.animation_decode_blocked(page);
        let stream = self.animations.get_mut(&page)?;
        stream.tick(now);
        if !allow_stream_requests || stream.retry_pending(now) {
            return None;
        }
        stream.next_request(restart_stream, self.max_texture_side)
    }

    pub fn request_animation_stream(&mut self, page: u32, request_kind: AnimationRequest) {
        if self.navigation_mode_follow_latest()
            || !self.can_request_animation_streams()
            || self.animation_decode_blocked(page)
        {
            return;
        }
        let Some(request_slot) = self
            .visible_pages()
            .iter()
            .position(|visible_page| *visible_page == page)
        else {
            return;
        };
        if self.animation_stream_request_ids[request_slot].is_some() {
            return;
        }
        let Some(stream) = self.animations.get_mut(&page) else {
            return;
        };
        let is_start = matches!(request_kind, AnimationRequest::Start(_));
        if !stream.begin_request(Instant::now(), is_start) {
            return;
        }
        let mut request = self.make_request(page, true);
        request.view_idx = self
            .active_animation_stream_view
            .unwrap_or_else(|| self.visible_current());
        let (id, loader_request_kind) = match request_kind {
            AnimationRequest::Start(mode) => (
                self.loader.send_animation_stream_start(request, mode),
                ViewerRequestKind::AnimationStreamStart(mode),
            ),
            AnimationRequest::Fill => (
                self.loader.send_animation_stream_fill(request),
                ViewerRequestKind::AnimationStreamFill,
            ),
        };

        self.requests.insert(id, page);
        self.animation_stream_request_ids[request_slot] = Some(id);
        self.animation_stream_request_kinds[request_slot] = Some(loader_request_kind);
        self.refresh_background_streaming();
    }

    fn prune(&mut self) {
        let center = self.current;
        let target_pages = self.active_display_pages();
        let visible_pages = self.visible_pages();
        let mut held_pages = target_pages
            .iter()
            .chain(visible_pages.iter())
            .copied()
            .collect::<HashSet<_>>();
        let interactive_candidates = self.interactive_cache_candidate_pages();
        let interactive_candidate_set = interactive_candidates
            .iter()
            .copied()
            .collect::<HashSet<_>>();
        held_pages.extend(interactive_candidates.iter().copied());

        self.interactive_bgra_cache.set_max_bytes_with_context(
            self.l2_total_budget_bytes,
            self.requested_current,
            &interactive_candidate_set,
        );

        self.animations.retain(|page, _| held_pages.contains(page));
        self.ready_animations
            .retain(|page, _| held_pages.contains(page));
        let refresh_pages = self
            .ready
            .keys()
            .copied()
            .chain(target_pages.iter().copied())
            .chain(visible_pages.iter().copied())
            .collect::<HashSet<_>>();
        for page in refresh_pages {
            self.refresh_ready_page(page);
        }
        self.errors.retain(|page, _| page.abs_diff(center) <= 5);
    }

    pub fn page_hint(&self, page: u32) -> Option<ImageFormatHint> {
        // Renderer may inspect the decoded frames; never decode image again
        // merely to obtain a format indicator.
        (self.has_display_frame(page) || self.animations.contains_key(&page))
            .then_some(ImageFormatHint::Unknown)
    }

    pub fn leading_cover_blank_spread(&self) -> bool {
        self.leading_cover_blank_spread_for(self.current)
    }

    pub fn leading_cover_blank_spread_for(&self, page: u32) -> bool {
        page == 0
            && self.cover_blank
            && !matches!(self.spread, SpreadMode::Single)
            && self.page_count > 0
    }

    pub fn toolbar_title(&self, page: u32, blank_label: &str) -> Option<String> {
        let pages = self.display_pages_for(page);
        let leading_blank = self.leading_cover_blank_spread_for(page);
        let page_label = |page: u32| self.page_display_labels.get(page as usize).cloned();
        if pages.len() == 1 && !leading_blank {
            return page_label(pages[0]);
        }
        let (left, right) = if leading_blank {
            let page = page_label(0)?;
            if self.direction == ReadingDirection::RightToLeft {
                (blank_label.to_owned(), page)
            } else {
                (page, blank_label.to_owned())
            }
        } else {
            (page_label(*pages.first()?)?, page_label(*pages.get(1)?)?)
        };
        Some(format!("{left} / {right}"))
    }

    fn bump_page_revision(&mut self, page: u32) {
        let revision = self.page_revisions.entry(page).or_default();
        *revision = revision.wrapping_add(1);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[path = "viewer_model_results.rs"]
mod results;
