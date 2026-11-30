use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, RwLock, mpsc},
    thread,
};

use crate::domain::viewer_policy::decode_layout::request_display_width_for_pair;
use crate::{
    domain::viewer_policy::{
        auto_spread_plan::AutoSpreadPlan,
        streaming_cache::{
            SimpleStreamingCachePolicy, StreamingCachePlan, StreamingCachePlanner,
            StreamingCacheStopReason, StreamingCompletionAdmissionInput,
            StreamingCompletionDropReason, desired_auto_streaming_sequence,
        },
        working_set::{
            BgAdmissionState, BgInflightEntry, BgRenderContext, PageRenderSignatureKey,
            RenderSignature,
        },
    },
    domain::{app_settings::ViewerQuality, archive::BookId, archive_settings::SpreadMode},
    infra::cache::viewer_bgra::{BgraCacheKey, BgraPageCache},
    infra::worker::viewer_loader::{
        ViewerLoadRequest, ViewerLoader, ViewerResult, ViewerResultKind,
    },
    repaint::RepaintNotifier,
};

type StreamingCacheContext = (
    Vec<u32>,
    std::collections::HashSet<u32>,
    std::collections::HashSet<u32>,
    std::collections::HashSet<u32>,
    Vec<u32>,
    StreamingCachePlan,
);

/// Viewer worker manager に渡す現在状態のスナップショット。
/// `requested_page` / `displayed_page` / `target_page` / visible pages は物理ページ index。
/// 優先順位は持たず、Policy / Planner が参照する入力だけを集める。
#[derive(Clone, Debug)]
pub(super) struct ViewerWorkerManagerSnapshot {
    pub(super) generation: u64,
    /// ViewerDocument 世代。worker-manager generation は viewport / demand 等で変化するため別管理。
    pub(super) document_generation: u64,
    pub(super) book_id: BookId,
    pub(super) book_path: Arc<Path>,
    pub(super) page_count: u32,
    pub(super) spread_setting: SpreadMode,
    pub(super) cover_blank: bool,
    pub(super) quality: ViewerQuality,
    /// ViewerState から共有される不変の AUTO display plan。
    pub(super) auto_spread_plan: Option<Arc<AutoSpreadPlan>>,
    /// Viewer が扱う物理ページ位置。
    pub(super) requested_page: u32,
    pub(super) displayed_page: u32,
    pub(super) target_page: u32,
    /// Viewer 上で現在表示中の先頭物理ページ。
    pub(super) visible_page_first: Option<u32>,
    /// Viewer 上で現在表示中の2枚目の物理ページ。
    pub(super) visible_page_second: Option<u32>,
    pub(super) loading: bool,
    pub(super) nav_mode_follow_latest: bool,
    pub(super) prefetch_dir: i32,
    pub(super) max_tex_side: u32,
    pub(super) full_equivalent_area_w: u32,
    pub(super) full_equivalent_area_h: u32,
    pub(super) background_worker_count: usize,
    pub(super) bgra_cache_max_mb: u16,
    pub(super) active_animation_stream_view: Option<u32>,
    pub(super) animation_stream_request_in_flight: bool,
}

impl ViewerWorkerManagerSnapshot {
    pub(super) fn current_generation(&self) -> u64 {
        self.generation
    }
}

fn bg_cache_saturation_reset_required(
    previous: Option<&ViewerWorkerManagerSnapshot>,
    next: &ViewerWorkerManagerSnapshot,
) -> bool {
    previous.is_none_or(|prev| {
        prev.book_id != next.book_id
            || prev.bgra_cache_max_mb != next.bgra_cache_max_mb
            || prev.quality != next.quality
            || prev.max_tex_side != next.max_tex_side
            || prev.full_equivalent_area_w != next.full_equivalent_area_w
            || prev.full_equivalent_area_h != next.full_equivalent_area_h
            || prev.spread_setting != next.spread_setting
            || prev.cover_blank != next.cover_blank
    })
}

fn streaming_candidate_limit(worker_capacity: usize) -> usize {
    worker_capacity.max(1).saturating_mul(4)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct L2StreamingStatus {
    pub(super) generation: u64,
    pub(super) document_generation: u64,
    pub(super) book_id: Option<BookId>,
    pub(super) settled: bool,
    pub(super) cache_revision: u64,
    pub(super) failed: bool,
    /// SPAD の追加予約分を除いた、現在本向け L2 BGRA8 cache の実使用量。
    pub(super) current_bytes: usize,
    /// SPAD の追加予約分を除いた、現在本向け L2 BGRA8 cache の有効上限。
    pub(super) max_bytes: usize,
    /// 現在本向けL2 BGRA8 cacheにある物理ページ数。同じページの別signatureは重複しない。
    pub(super) cached_page_count: usize,
}

#[derive(Debug)]
enum ViewerWorkerManagerCommand {
    Update(ViewerWorkerManagerSnapshot),
    ClearBgAdmissionState,
    WakeAfterCacheWrite,
    Shutdown,
}

/// Policy / Planner / BG worker / BGRA8 cache を接続して実行する窓口。
/// 優先順位は持たず、snapshot を受けて計画を回すだけに留める。
pub(super) struct ViewerWorkerManagerHandle {
    command_tx: mpsc::Sender<ViewerWorkerManagerCommand>,
    notification_rx: Mutex<mpsc::Receiver<L2StreamingStatus>>,
    loader: Arc<ViewerLoader>,
    bg_bgra_cache: Arc<RwLock<BgraPageCache>>,
}

impl ViewerWorkerManagerHandle {
    pub(super) fn spawn(loader: Arc<ViewerLoader>, repaint: RepaintNotifier) -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (notification_tx, notification_rx) = mpsc::channel();
        let bg_bgra_cache = Arc::new(RwLock::new(BgraPageCache::new()));
        let bg_bgra_cache_thread = Arc::clone(&bg_bgra_cache);
        let thread_loader = Arc::clone(&loader);

        thread::Builder::new()
            .name("viewer-worker-manager".into())
            .spawn(move || {
                worker_manager_loop(
                    thread_loader,
                    bg_bgra_cache_thread,
                    repaint,
                    command_rx,
                    notification_tx,
                )
            })
            .expect("viewer worker manager thread spawn");

        Self {
            command_tx,
            notification_rx: Mutex::new(notification_rx),
            bg_bgra_cache,
            loader,
        }
    }

    pub(super) fn update_state(&self, snapshot: ViewerWorkerManagerSnapshot) {
        self.send_command(ViewerWorkerManagerCommand::Update(snapshot));
    }

    pub(super) fn clear_bg_admission_state(&self) {
        self.send_command(ViewerWorkerManagerCommand::ClearBgAdmissionState);
    }

    pub(super) fn wake_after_cache_write(&self) {
        self.send_command(ViewerWorkerManagerCommand::WakeAfterCacheWrite);
    }

    fn send_command(&self, command: ViewerWorkerManagerCommand) {
        if self.command_tx.send(command).is_ok() {
            self.loader.wake_background_manager();
        }
    }

    pub(super) fn try_recv_notification(&self) -> Option<L2StreamingStatus> {
        self.notification_rx.try_lock().ok()?.try_recv().ok()
    }

    pub(super) fn bg_bgra_cache(&self) -> Arc<RwLock<BgraPageCache>> {
        Arc::clone(&self.bg_bgra_cache)
    }
}

impl Drop for ViewerWorkerManagerHandle {
    fn drop(&mut self) {
        self.send_command(ViewerWorkerManagerCommand::Shutdown);
    }
}

#[derive(Default)]
struct ViewerWorkerManagerState {
    snapshot: Option<ViewerWorkerManagerSnapshot>,
    demand_invalidated: bool,
    status: L2StreamingStatus,
    bg_cache_saturated: bool,
    bg_admission_state: HashMap<PageRenderSignatureKey, BgAdmissionState>,
    bg_inflight_by_request_id: HashMap<u64, BgInflightEntry>,
    prefetch_inflight_pages_by_shard: Vec<Option<u32>>,
    deferred_results: Vec<ViewerResult>,
}

fn worker_manager_loop(
    loader: Arc<ViewerLoader>,
    bg_bgra_cache: Arc<RwLock<BgraPageCache>>,
    repaint: RepaintNotifier,
    command_rx: mpsc::Receiver<ViewerWorkerManagerCommand>,
    notification_tx: mpsc::Sender<L2StreamingStatus>,
) {
    let mut state = ViewerWorkerManagerState {
        prefetch_inflight_pages_by_shard: vec![None; loader.background_worker_count],
        ..ViewerWorkerManagerState::default()
    };

    loop {
        let mut replan = false;
        let mut cache_read_waiting = false;
        loop {
            match command_rx.try_recv() {
                Ok(ViewerWorkerManagerCommand::Update(snapshot)) => {
                    let quality_changed = state
                        .snapshot
                        .as_ref()
                        .is_some_and(|previous| previous.quality != snapshot.quality);
                    if quality_changed && let Ok(mut cache) = bg_bgra_cache.write() {
                        cache.retain_quality(snapshot.quality);
                    }
                    if bg_cache_saturation_reset_required(state.snapshot.as_ref(), &snapshot)
                        || state.snapshot.as_ref().is_some_and(|prev| {
                            prev.document_generation != snapshot.document_generation
                        })
                    {
                        state.bg_cache_saturated = false;
                        state.bg_admission_state.clear();
                        state.bg_inflight_by_request_id.clear();
                        state.prefetch_inflight_pages_by_shard =
                            vec![None; snapshot.background_worker_count.max(1)];
                        state.deferred_results.clear();
                    }
                    // Inflight requests own their slots until their results arrive,
                    // even when the current demand has changed.
                    state.snapshot = Some(snapshot);
                    state.demand_invalidated = false;
                    replan = true;
                }
                Ok(ViewerWorkerManagerCommand::ClearBgAdmissionState) => {
                    state.demand_invalidated = true;
                    state.bg_admission_state.clear();
                }
                Ok(ViewerWorkerManagerCommand::WakeAfterCacheWrite) => {
                    cache_read_waiting = true;
                    replan = true;
                }
                Ok(ViewerWorkerManagerCommand::Shutdown)
                | Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }

        let mut results = Vec::new();
        while let Some(result) = loader.try_recv_background() {
            results.push(result);
        }
        let had_result = !results.is_empty();
        let mut should_pump = false;
        if state.demand_invalidated {
            state.deferred_results.extend(results);
        } else {
            let deferred = std::mem::take(&mut state.deferred_results);
            for result in deferred.into_iter().chain(results) {
                should_pump |=
                    handle_background_result_streaming(&bg_bgra_cache, &mut state, result);
            }
        }
        if replan || should_pump || (state.demand_invalidated && state.status.settled) {
            let status = if state.demand_invalidated {
                L2StreamingStatus {
                    settled: false,
                    ..state.status.clone()
                }
            } else {
                pump_background_work(&loader, &bg_bgra_cache, &mut state)
            };
            if status != state.status {
                let _ = notification_tx.send(status.clone());
                state.status = status;
                cache_read_waiting = true;
            }
        }
        if cache_read_waiting {
            repaint.request_repaint();
        }
        // Channel tokens coalesce; every publication precedes its wake.
        // Only this worker receives background decoder results.
        if !had_result && !loader.wait_background_event() {
            return;
        }
    }
}

fn streaming_anchor_page(snapshot: &ViewerWorkerManagerSnapshot) -> u32 {
    navigation_base_page(snapshot).min(snapshot.page_count.saturating_sub(1))
}

fn streaming_anchor_source(snapshot: &ViewerWorkerManagerSnapshot) -> &'static str {
    if snapshot.nav_mode_follow_latest {
        "target_page"
    } else if snapshot.loading {
        "requested_page"
    } else {
        "displayed_page"
    }
}

fn bg_cache_limit_bytes(snapshot: &ViewerWorkerManagerSnapshot) -> usize {
    (snapshot.bgra_cache_max_mb as usize)
        .saturating_mul(1024)
        .saturating_mul(1024)
}

fn bg_cache_page_eviction_bytes(bg_bgra_cache: &BgraPageCache) -> HashMap<u32, usize> {
    let mut page_eviction_bytes: HashMap<u32, usize> = HashMap::new();
    for entry in bg_bgra_cache.ready_entry_snapshots() {
        let bytes = page_eviction_bytes.entry(entry.page).or_insert(0usize);
        *bytes = (*bytes).saturating_add(entry.bytes);
    }
    page_eviction_bytes
}

fn bg_cache_protected_pages(snapshot: &ViewerWorkerManagerSnapshot) -> HashSet<u32> {
    let (visible_left, visible_right) = snapshot_visible_pages(snapshot);
    let mut protected_pages = HashSet::new();
    for page in [visible_left, visible_right].into_iter().flatten() {
        protected_pages.insert(page);
    }
    protected_pages
}

fn build_streaming_cache_context(
    snapshot: &ViewerWorkerManagerSnapshot,
    state: &ViewerWorkerManagerState,
    bg_cache_pages: &[u32],
    cache_current_bytes: usize,
    cache_max_bytes: usize,
    cache_saturated: bool,
    worker_capacity: usize,
) -> StreamingCacheContext {
    // Policy で順序を作り、Planner で cache / inflight / budget と照合する。
    // Manager は結果をそのまま実行し、ここで優先順位を再計算しない。
    let current_physical_page =
        streaming_anchor_page(snapshot).min(snapshot.page_count.saturating_sub(1));
    let (visible_left, visible_right) = snapshot_visible_pages(snapshot);
    let mut visible_pages = Vec::new();
    let mut visible_page_set = HashSet::new();
    for page in [visible_left, visible_right].into_iter().flatten() {
        if visible_page_set.insert(page) {
            visible_pages.push(page);
        }
    }
    let protected_pages = visible_page_set.clone();
    let too_large_pages = state
        .bg_admission_state
        .iter()
        .filter_map(|(key, admission)| {
            matches!(
                *admission,
                BgAdmissionState::TooLargeForBgBgra | BgAdmissionState::InsertDidNotSurvive
            )
            .then_some(key.page)
        })
        .collect::<HashSet<_>>();
    let inflight_pages = state
        .bg_inflight_by_request_id
        .values()
        .map(|entry| entry.page)
        .collect::<HashSet<_>>();
    let desired_sequence = if snapshot.spread_setting == SpreadMode::Auto {
        if let Some(plan) = snapshot.auto_spread_plan.as_deref() {
            desired_auto_streaming_sequence(
                plan,
                current_physical_page,
                snapshot.page_count,
                visible_pages.iter().copied(),
            )
        } else {
            SimpleStreamingCachePolicy::new(
                current_physical_page,
                snapshot.page_count,
                visible_pages.clone(),
            )
            .desired_sequence()
        }
    } else {
        SimpleStreamingCachePolicy::new(
            current_physical_page,
            snapshot.page_count,
            visible_pages.clone(),
        )
        .desired_sequence()
    };
    let plan = StreamingCachePlanner::plan(
        &desired_sequence,
        bg_cache_pages,
        cache_current_bytes,
        cache_max_bytes,
        cache_saturated,
        streaming_candidate_limit(worker_capacity),
        &inflight_pages,
        &too_large_pages,
        &visible_page_set,
        &protected_pages,
        worker_capacity,
    );
    (
        visible_pages,
        visible_page_set,
        protected_pages,
        too_large_pages,
        desired_sequence,
        plan,
    )
}

fn refresh_bg_bgra_cache_limit(
    bg_bgra_cache: &mut BgraPageCache,
    snapshot: &ViewerWorkerManagerSnapshot,
) -> (Vec<u32>, usize, usize) {
    let protected_pages = bg_cache_protected_pages(snapshot);
    let current_physical_page =
        streaming_anchor_page(snapshot).min(snapshot.page_count.saturating_sub(1));
    let max_bytes = bg_cache_limit_bytes(snapshot);
    let _ = bg_bgra_cache.set_max_bytes_with_context(
        max_bytes,
        current_physical_page,
        &protected_pages,
    );
    (
        bg_bgra_cache.page_order(),
        bg_bgra_cache.current_bytes(),
        bg_bgra_cache.max_bytes(),
    )
}

fn bg_result_is_stale(
    snapshot: &ViewerWorkerManagerSnapshot,
    entry: &BgInflightEntry,
) -> Option<&'static str> {
    let ctx = &entry.render_context;
    if snapshot.book_id != ctx.book_id {
        return Some("book_changed");
    }
    if snapshot.quality != ctx.quality {
        return Some("render_condition_changed");
    }
    if snapshot.max_tex_side != ctx.max_tex_side {
        return Some("render_condition_changed");
    }
    if snapshot.full_equivalent_area_w != ctx.full_equivalent_area_w
        || snapshot.full_equivalent_area_h != ctx.full_equivalent_area_h
    {
        return Some("render_condition_changed");
    }
    if snapshot.spread_setting != ctx.spread_setting || snapshot.cover_blank != ctx.cover_blank {
        return Some("render_condition_changed");
    }
    let current_layout = resolve_candidate_layout(snapshot, entry.page);
    let current_signature = RenderSignature::from_decode_request(
        snapshot.quality,
        current_layout.page_decode_w,
        current_layout.page_decode_h,
        snapshot.max_tex_side,
        snapshot.full_equivalent_area_w,
    );
    if current_layout.effective_spread != ctx.spread_mode
        || current_signature != entry.render_signature
    {
        return Some("render_condition_changed");
    }
    None
}

fn dispatch_streaming_pages(
    loader: &ViewerLoader,
    state: &mut ViewerWorkerManagerState,
    snapshot: &ViewerWorkerManagerSnapshot,
    dispatch_pages: Vec<u32>,
) -> usize {
    let mut dispatched = 0;
    for page in dispatch_pages {
        if state.bg_inflight_by_request_id.len() >= snapshot.background_worker_count {
            break;
        }
        let shard = page as usize % snapshot.background_worker_count.max(1);
        if state.prefetch_inflight_pages_by_shard[shard].is_some() {
            continue;
        }
        let layout = resolve_candidate_layout(snapshot, page);
        let render_signature = RenderSignature::from_decode_request(
            snapshot.quality,
            layout.page_decode_w,
            layout.page_decode_h,
            snapshot.max_tex_side,
            snapshot.full_equivalent_area_w,
        );
        let request_id = loader.send_request(ViewerLoadRequest {
            path: Arc::clone(&snapshot.book_path),
            view_idx: page,
            page_left: Some(page),
            page_right: None,
            display_w: layout.page_decode_w,
            display_h: layout.page_decode_h,
            full_equivalent_w: snapshot.full_equivalent_area_w,
            quality: snapshot.quality,
            max_tex_side: snapshot.max_tex_side,
            frame_cache_cap: frame_cache_cap_from_worker_count(snapshot.background_worker_count),
            nav_id: snapshot.generation,
            interactive: false,
        });
        state.bg_inflight_by_request_id.insert(
            request_id,
            BgInflightEntry {
                page,
                render_signature,
                render_context: BgRenderContext {
                    book_id: snapshot.book_id.clone(),
                    quality: snapshot.quality,
                    spread_setting: snapshot.spread_setting.clone(),
                    spread_mode: layout.effective_spread,
                    cover_blank: snapshot.cover_blank,
                    full_equivalent_area_w: snapshot.full_equivalent_area_w,
                    full_equivalent_area_h: snapshot.full_equivalent_area_h,
                    max_tex_side: snapshot.max_tex_side,
                },
            },
        );
        state.prefetch_inflight_pages_by_shard[shard] = Some(page);
        dispatched += 1;
    }
    dispatched
}

fn handle_background_result_streaming(
    bg_bgra_cache: &RwLock<BgraPageCache>,
    state: &mut ViewerWorkerManagerState,
    result: ViewerResult,
) -> bool {
    let Some(entry) = state.bg_inflight_by_request_id.remove(&result.request_id) else {
        return false;
    };
    release_prefetch_inflight_slot(state, entry.page);
    let Some(snapshot) = state.snapshot.clone() else {
        return false;
    };
    if bg_result_is_stale(&snapshot, &entry).is_some() {
        return false;
    }

    let frames = result
        .left
        .as_ref()
        .filter(|_| !result.left_is_animation_stream);
    let Some((frames, bytes)) = frames
        .and_then(|frames| {
            BgraPageCache::static_bgra_bytes(frames.as_ref()).map(|bytes| (frames, bytes))
        })
        .filter(|_| {
            !result.cancelled && result.error.is_none() && result.kind == ViewerResultKind::Display
        })
    else {
        return false;
    };
    let Some(content_identity) = result.left_content_identity else {
        return false;
    };
    let key = BgraCacheKey {
        page: entry.page,
        render_signature: entry.render_signature,
    };
    let Ok(mut cache) = bg_bgra_cache.write() else {
        return false;
    };
    let (bg_cache_pages, bg_cache_current_bytes, bg_cache_max_bytes) =
        refresh_bg_bgra_cache_limit(&mut cache, &snapshot);
    let page_eviction_bytes = bg_cache_page_eviction_bytes(&cache);
    let available_slots = snapshot
        .background_worker_count
        .saturating_sub(state.bg_inflight_by_request_id.len());
    let (_, visible_page_set, protected_pages, _, desired_sequence, _plan) =
        build_streaming_cache_context(
            &snapshot,
            state,
            &bg_cache_pages,
            bg_cache_current_bytes,
            bg_cache_max_bytes,
            state.bg_cache_saturated,
            available_slots,
        );
    let existing_exact_bytes = cache
        .ready_entry_snapshots()
        .into_iter()
        .find(|snapshot| {
            snapshot.key.page == entry.page
                && snapshot.key.render_signature == entry.render_signature
        })
        .map(|snapshot| snapshot.bytes)
        .unwrap_or(0);
    let admission =
        StreamingCachePlanner::plan_completion_admission(StreamingCompletionAdmissionInput {
            desired_sequence: &desired_sequence,
            cache_pages: &bg_cache_pages,
            page_eviction_bytes: &page_eviction_bytes,
            cache_current_bytes: bg_cache_current_bytes.saturating_sub(existing_exact_bytes),
            cache_max_bytes: bg_cache_max_bytes,
            completed_page: entry.page,
            completed_entry_bytes: bytes,
            visible_pages: &visible_page_set,
            protected_pages: &protected_pages,
        });

    if !admission.admit {
        if matches!(
            admission.drop_reason,
            Some(StreamingCompletionDropReason::TooLargeForBgBgra)
        ) {
            state
                .bg_admission_state
                .insert(entry.key(), BgAdmissionState::TooLargeForBgBgra);
        }

        return true;
    }

    let inserted = cache.insert_with_eviction_candidates(
        key,
        Arc::clone(frames),
        "background",
        content_identity,
        &admission.evict_candidates,
        &protected_pages,
    );
    if inserted.eviction.evicted_count > 0 || !inserted.inserted_survived {
        state.bg_cache_saturated = true;
    }
    if !inserted.inserted || !inserted.inserted_survived {
        state
            .bg_admission_state
            .insert(entry.key(), BgAdmissionState::InsertDidNotSurvive);
        return true;
    }

    state
        .bg_admission_state
        .insert(entry.key(), BgAdmissionState::Admissible);
    true
}

fn release_prefetch_inflight_slot(state: &mut ViewerWorkerManagerState, page: u32) {
    let shard_count = state.prefetch_inflight_pages_by_shard.len().max(1);
    let shard = page as usize % shard_count;
    if let Some(slot) = state.prefetch_inflight_pages_by_shard.get_mut(shard)
        && *slot == Some(page)
    {
        *slot = None;
    }
}

fn pump_background_work(
    loader: &ViewerLoader,
    bg_bgra_cache: &RwLock<BgraPageCache>,
    state: &mut ViewerWorkerManagerState,
) -> L2StreamingStatus {
    let Some(snapshot) = state.snapshot.clone() else {
        return L2StreamingStatus::default();
    };
    let mut status = L2StreamingStatus {
        generation: snapshot.generation,
        document_generation: snapshot.document_generation,
        book_id: Some(snapshot.book_id.clone()),
        ..L2StreamingStatus::default()
    };
    let pages = {
        let Ok(mut cache) = bg_bgra_cache.write() else {
            status.failed = true;
            status.current_bytes = state.status.current_bytes;
            status.max_bytes = state.status.max_bytes;
            status.cached_page_count = state.status.cached_page_count;
            status.cache_revision = state.status.cache_revision;
            return status;
        };
        let (pages, current, max) = refresh_bg_bgra_cache_limit(&mut cache, &snapshot);
        status.current_bytes = current;
        status.max_bytes = max;
        status.cached_page_count = pages.len();
        status.cache_revision = cache.mutation_revision();
        pages
    };
    if snapshot.page_count == 0
        || snapshot.active_animation_stream_view.is_some()
        || snapshot.animation_stream_request_in_flight
        || snapshot.prefetch_dir == 0
    {
        return status;
    }

    let available_slots = snapshot
        .background_worker_count
        .saturating_sub(state.bg_inflight_by_request_id.len());
    let (_, _, _, _, _, plan) = build_streaming_cache_context(
        &snapshot,
        state,
        &pages,
        status.current_bytes,
        status.max_bytes,
        state.bg_cache_saturated,
        available_slots,
    );
    let normal_stop = matches!(
        plan.stop_reason,
        Some(
            StreamingCacheStopReason::NoDispatchablePages
                | StreamingCacheStopReason::CacheFullNoPriorityImprovement
        )
    );
    let dispatched = dispatch_streaming_pages(loader, state, &snapshot, plan.dispatch_pages);
    status.settled = normal_stop && dispatched == 0 && state.bg_inflight_by_request_id.is_empty();
    status
}

/// streaming / working-set の基準に使う物理ページ。
/// forced-spread index でも Auto plan 単位でもない。
fn navigation_base_page(snapshot: &ViewerWorkerManagerSnapshot) -> u32 {
    if snapshot.nav_mode_follow_latest {
        snapshot.target_page
    } else if snapshot.loading {
        snapshot.requested_page
    } else {
        snapshot.displayed_page
    }
}

/// Viewer 上で現在表示中の物理ページ。
fn snapshot_visible_pages(snapshot: &ViewerWorkerManagerSnapshot) -> (Option<u32>, Option<u32>) {
    (snapshot.visible_page_first, snapshot.visible_page_second)
}

fn is_leading_cover_blank_spread(
    snapshot: &ViewerWorkerManagerSnapshot,
    physical_page: u32,
) -> bool {
    snapshot.cover_blank
        && physical_page == 0
        && !matches!(snapshot.spread_setting, SpreadMode::Single)
        && snapshot.page_count > 0
}

#[derive(Clone, Copy, Debug)]
struct BgCandidateLayout {
    effective_spread: bool,
    page_decode_w: u32,
    page_decode_h: u32,
}

/// 現在の設定から、候補物理ページに対応するページを解決する。
fn resolve_candidate_pages(
    snapshot: &ViewerWorkerManagerSnapshot,
    physical_page: u32,
) -> (Option<u32>, Option<u32>) {
    if snapshot.page_count == 0 || physical_page >= snapshot.page_count {
        return (None, None);
    }
    if is_leading_cover_blank_spread(snapshot, physical_page) {
        return (Some(0), None);
    }
    match snapshot.spread_setting {
        SpreadMode::Auto => snapshot
            .auto_spread_plan
            .as_deref()
            .and_then(|plan| plan.pages_for_logical_page(physical_page))
            .map(|(first, second)| (Some(first), second))
            .unwrap_or((Some(physical_page), None)),
        SpreadMode::Spread => {
            if snapshot.cover_blank && physical_page == 0 {
                (Some(0), None)
            } else if physical_page + 1 < snapshot.page_count {
                (Some(physical_page), Some(physical_page + 1))
            } else {
                (Some(physical_page), None)
            }
        }
        SpreadMode::Single => (Some(physical_page), None),
    }
}

/// 候補物理ページの decode レイアウトを作る。
fn resolve_candidate_layout(
    snapshot: &ViewerWorkerManagerSnapshot,
    physical_page: u32,
) -> BgCandidateLayout {
    let (_page_left, page_right) = resolve_candidate_pages(snapshot, physical_page);
    let effective_spread =
        page_right.is_some() || is_leading_cover_blank_spread(snapshot, physical_page);
    // L2 stores one page at the existing Single/full-equivalent width, regardless of pairing.
    let page_decode_w = request_display_width_for_pair(snapshot.full_equivalent_area_w, false);
    BgCandidateLayout {
        effective_spread,
        page_decode_w,
        page_decode_h: snapshot.full_equivalent_area_h,
    }
}

fn frame_cache_cap_from_worker_count(worker_count: usize) -> usize {
    crate::infra::worker::viewer_loader::frame_cache_cap_from_worker_count(worker_count)
}
