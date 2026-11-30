//! Viewer window state, input handling, and rendering.
#[cfg(debug_assertions)]
use super::super::viewer_model::L2CacheDebugSnapshot;
use super::super::viewer_model::apply_reading_direction_order;
use super::*;
#[path = "viewer/canvas.rs"]
mod canvas;
#[path = "viewer/dialogs.rs"]
mod dialogs;
#[path = "viewer/header.rs"]
mod header;
#[path = "viewer/help.rs"]
mod help;
#[path = "viewer/l1_frame_store.rs"]
mod l1_frame_store;
#[path = "viewer/menus.rs"]
mod menus;
#[path = "viewer/presentation.rs"]
mod presentation;
#[path = "viewer/progress_row.rs"]
mod progress_row;
#[path = "viewer/toolbar.rs"]
mod toolbar;
use crate::domain::viewer_policy::auto_spread_plan::next_spread_setting;
use crate::domain::viewer_policy::gpu_texture_limit::resolve_max_texture_side;
use crate::domain::viewer_policy::working_set::DisplayRequirement;
use crate::domain::viewer_policy::working_set::RenderSignature;
use canvas::{
    BoundaryPreviewSnapshot, ViewerCanvas, ViewerCanvasInput, ViewerCanvasPage, ViewerCanvasWarmup,
};
use dialogs::{ViewerDialogs, ViewerDialogsInput};
use gpui_kit::component::notification::Notification;
use header::{ViewerHeader, ViewerHeaderInput};
use help::{ViewerHelp, ViewerHelpInput};
use l1_frame_store::L1FrameStore;
use menus::add_viewer_context_menu;
use progress_row::{ViewerProgressRow, ViewerProgressRowEvent, ViewerProgressRowInput};
use toolbar::{ExternalToolButtonInput, ViewerToolbar, ViewerToolbarInput};

const VIEWER_KEY_CONTEXT: &str = "Viewer";

struct ViewerErrorNotification;
struct ViewerGpuUploadNotification;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewerShortcutKind {
    PreviousPage,
    NextPage,
    PreviousPageLogical,
    NextPageLogical,
    PreviousBook,
    NextBook,
    FirstPage,
    LastPage,
    ToggleSlideshow,
    MarkDeleteRange,
    DeletePageOrBook,
    EnterBoundaryPreview,
    Escape,
    ToggleFullscreen,
}

#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(no_json)]
struct ViewerShortcut {
    key: String,
    kind: ViewerShortcutKind,
}

#[derive(Clone)]
struct BookNavigationResponse {
    request_id: u64,
    open_attempt_id: u64,
    source_generation: u64,
    navigation_generation: u64,
    path: PathBuf,
    book_state: ViewerBookState,
}

#[derive(Clone)]
struct NavigationOpenContext {
    request_id: u64,
    target_request_id: u64,
    open_attempt_id: u64,
    direction: &'static str,
    source_generation: u64,
    navigation_generation: u64,
    path: PathBuf,
    book_state: ViewerBookState,
    is_resync: bool,
}

struct ViewerOpenAttempt {
    open_attempt_id: u64,
    navigation_context: Option<NavigationOpenContext>,
    opened_path: PathBuf,
    preload: Vec<crate::gpui_port::viewer_model::SpadPromotionPage>,
    pending_delete_spad_targets: Option<DeleteAndNextSpadTargets>,
}

struct PendingSpadPromotion {
    promotion: crate::gpui_port::viewer_model::SpadPromotionPage,
    document_session_id: u64,
    open_generation: u64,
}

pub(super) struct ViewerInitialState {
    pub(super) settings: SettingsStore,
    pub(super) app_settings: AppSettings,
    pub(super) document: ViewerDocument,
    pub(super) resources: PerformanceResources,
    pub(super) app_settings_revision: Option<(SystemTime, u64)>,
}

pub(super) fn init_keybindings(cx: &mut App) {
    let binding = |key: &'static str, kind: ViewerShortcutKind| {
        KeyBinding::new(
            key,
            ViewerShortcut {
                key: key.to_owned(),
                kind,
            },
            Some(VIEWER_KEY_CONTEXT),
        )
    };
    cx.bind_keys([
        binding("left", ViewerShortcutKind::PreviousPage),
        binding("a", ViewerShortcutKind::PreviousPage),
        binding("pageup", ViewerShortcutKind::PreviousPageLogical),
        binding("right", ViewerShortcutKind::NextPage),
        binding("d", ViewerShortcutKind::NextPage),
        binding("pagedown", ViewerShortcutKind::NextPageLogical),
        binding("up", ViewerShortcutKind::PreviousBook),
        binding("w", ViewerShortcutKind::PreviousBook),
        binding("down", ViewerShortcutKind::NextBook),
        binding("s", ViewerShortcutKind::NextBook),
        binding("home", ViewerShortcutKind::FirstPage),
        binding("end", ViewerShortcutKind::LastPage),
        binding("space", ViewerShortcutKind::ToggleSlideshow),
        binding("m", ViewerShortcutKind::MarkDeleteRange),
        binding("delete", ViewerShortcutKind::DeletePageOrBook),
        binding("enter", ViewerShortcutKind::EnterBoundaryPreview),
        binding("escape", ViewerShortcutKind::Escape),
        binding("f11", ViewerShortcutKind::ToggleFullscreen),
    ]);
}

type PendingPageDelete = (PathBuf, BookId, Option<Vec<String>>);
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) struct L1FrameRevision {
    pub(super) open_generation: u64,
    pub(super) content_revision: u64,
}

struct UnkeyedVisibleFrame {
    frames: std::sync::Weak<Vec<FrameData>>,
    image: Option<Arc<RenderImage>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AnimationVisibleFrameKey {
    open_generation: u64,
    document_session_id: u64,
    document_generation: u64,
    page_revision: u64,
    animation_revision: u64,
    viewport: (u32, u32),
    max_texture_side: u32,
}

#[derive(Clone)]
pub(super) struct ResolvedViewerPage {
    pub(super) page: u32,
    pub(super) image: Option<Arc<RenderImage>>,
    pub(super) source: &'static str,
    pub(super) signature: Option<PageRenderSignatureKey>,
    pub(super) revision: Option<L1FrameRevision>,
    pub(super) page_revision: Option<u64>,
    pub(super) content_revision: Option<u64>,
    pub(super) animation_revision: Option<u64>,
}

#[derive(Clone)]
struct ViewerDisplaySnapshot {
    source: PathBuf,
    pages: Vec<ResolvedViewerPage>,
    book_title: String,
    page_title: Option<String>,
    progress_label: String,
    displayed_page: u32,
    page_count: u32,
    direction: ReadingDirection,
    leading_cover_blank: bool,
    library_actions_available: bool,
    favorite_state: ViewerFavoriteState,
    favorite_pending: bool,
    spread_setting: SpreadMode,
    cover_blank: bool,
    reading_direction_override: Option<ReadingDirection>,
    global_reading_direction: ReadingDirection,
    quality_override: Option<ViewerQuality>,
    slideshow_active: bool,
    slideshow_interval_secs: f32,
    delete_start: Option<u32>,
    delete_end: Option<u32>,
    help_boundary_preview_direction: Option<BoundaryPreviewDirection>,
}

struct PreparedViewerPages {
    target_error: Option<String>,
    target_ready: bool,
    keep_previous_display: bool,
    pending_placeholder_visible: bool,
    display_pages: Vec<ResolvedViewerPage>,
    leading_cover_blank: bool,
    direction: ReadingDirection,
    viewport: (u32, u32),
    retained_book_display: bool,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CacheUsageSnapshot {
    pages: usize,
    used_bytes: usize,
    budget_bytes: usize,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum L2CacheSnapshot {
    Current(CacheUsageSnapshot),
    NotAcquired,
    OldGeneration,
    DifferentBook,
    Failed,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpadCacheSnapshot {
    pages: usize,
    used_bytes: usize,
    budget_bytes: usize,
    state: &'static str,
}

#[cfg(debug_assertions)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct ViewerCacheOverlaySnapshot {
    l1_future: CacheUsageSnapshot,
    l1_history: CacheUsageSnapshot,
    l2_ram: L2CacheSnapshot,
    spad_prev: Option<SpadCacheSnapshot>,
    spad_next: Option<SpadCacheSnapshot>,
}

#[cfg(debug_assertions)]
struct ViewerCacheOverlay {
    snapshot: ViewerCacheOverlaySnapshot,
    position: (f32, f32),
    drag_offset: Option<(f32, f32)>,
    parent_bounds: (f32, f32, f32, f32),
    panel_size: (f32, f32),
    _activation: Subscription,
}

#[cfg(debug_assertions)]
impl ViewerCacheOverlay {
    fn clamp_position(&mut self) {
        let (_, _, width, height) = self.parent_bounds;
        self.position.0 = self
            .position
            .0
            .clamp(0., (width - self.panel_size.0).max(0.));
        self.position.1 = self
            .position
            .1
            .clamp(0., (height - self.panel_size.1).max(0.));
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct GpuUploadFailureKey {
    source: PathBuf,
    page: u32,
    image_id: usize,
    open_generation: u64,
    viewport: (u32, u32),
    signature: Option<RenderSignature>,
    content_revision: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GpuWarmupDemandKey {
    document_session_id: u64,
    open_generation: u64,
    document_generation: u64,
    spad_promotion_revision: u64,
    current_page: u32,
    page_count: u32,
    viewport: (u32, u32),
    full_equivalent_viewport: (u32, u32),
    max_texture_side: u32,
    direction: ReadingDirection,
    spread_setting_tag: u8,
    cover_blank: bool,
    quality: ViewerQuality,
    visible_pages: Vec<u32>,
    l2_ready_revision: u64,
    input_fingerprint: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GpuWarmupReadyInputKey {
    document_session_id: u64,
    open_generation: u64,
    document_generation: u64,
    l2_ready_revision: u64,
    spad_promotion_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GpuWarmupDisplayInputKey {
    document_session_id: u64,
    open_generation: u64,
    document_generation: u64,
    current_page: u32,
    page_count: u32,
    viewport: (u32, u32),
    full_equivalent_viewport: (u32, u32),
    max_texture_side: u32,
    direction: ReadingDirection,
    spread_setting_tag: u8,
    cover_blank: bool,
    quality: ViewerQuality,
    visible_pages: Vec<u32>,
}

impl GpuWarmupDisplayInputKey {
    fn matches_demand(&self, demand: &GpuWarmupDemandKey) -> bool {
        self.document_session_id == demand.document_session_id
            && self.open_generation == demand.open_generation
            && self.document_generation == demand.document_generation
            && self.current_page == demand.current_page
            && self.page_count == demand.page_count
            && self.viewport == demand.viewport
            && self.full_equivalent_viewport == demand.full_equivalent_viewport
            && self.max_texture_side == demand.max_texture_side
            && self.direction == demand.direction
            && self.spread_setting_tag == demand.spread_setting_tag
            && self.cover_blank == demand.cover_blank
            && self.quality == demand.quality
            && self.visible_pages == demand.visible_pages
    }
}

#[derive(Default)]
struct GpuWarmupInputCache {
    ready_key: Option<GpuWarmupReadyInputKey>,
    ready_entries: Vec<crate::domain::viewer_policy::gpu_warmup::BgraReadyEntrySnapshot>,
    filtered_ready_key: Option<(GpuWarmupReadyInputKey, u64)>,
    filtered_ready_entries: Vec<crate::domain::viewer_policy::gpu_warmup::BgraReadyEntrySnapshot>,
    display_key: Option<GpuWarmupDisplayInputKey>,
    desired_future_pages: Vec<u32>,
    desired_future_requirements: HashMap<u32, DisplayRequirement>,
    candidate_key: Option<(GpuWarmupReadyInputKey, GpuWarmupDisplayInputKey, u64)>,
    ordered_candidates: Vec<crate::domain::viewer_policy::gpu_warmup::GpuWarmupCandidateSnapshot>,
}

fn warmup_spread_setting_tag(setting: &SpreadMode) -> u8 {
    match setting {
        SpreadMode::Auto => 0,
        SpreadMode::Single => 1,
        SpreadMode::Spread => 2,
    }
}

#[derive(Clone, Copy)]
enum GpuWarmupOutcome {
    Advanced,
    SpadPromotionAdvanced,
    Settled,
    RejectedCandidate,
}

#[cfg(debug_assertions)]
impl Render for ViewerCacheOverlay {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let overlay = cx.entity().downgrade();
        let measurement = gpui_kit::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let geometry = (
                    bounds.origin.x / px(1.),
                    bounds.origin.y / px(1.),
                    bounds.size.width / px(1.),
                    bounds.size.height / px(1.),
                );
                let _ = overlay.update(cx, |this, cx| {
                    if this.parent_bounds != geometry {
                        let old = this.position;
                        this.parent_bounds = geometry;
                        this.clamp_position();
                        if this.position != old {
                            cx.notify();
                        }
                    }
                });
                let moving = overlay.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let _ = moving.update(cx, |this, cx| {
                        if let Some((dx, dy)) = this.drag_offset {
                            if !event.dragging() {
                                this.drag_offset = None;
                            } else {
                                let old = this.position;
                                this.position = (
                                    event.position.x / px(1.) - this.parent_bounds.0 - dx,
                                    event.position.y / px(1.) - this.parent_bounds.1 - dy,
                                );
                                this.clamp_position();
                                if this.position != old {
                                    cx.notify();
                                }
                            }
                            cx.stop_propagation();
                        }
                    });
                });
                window.on_mouse_event(move |event: &gpui_kit::MouseUpEvent, phase, _, cx| {
                    if !phase.capture() || event.button != MouseButton::Left {
                        return;
                    }
                    let _ = overlay.update(cx, |this, cx| {
                        if this.drag_offset.take().is_some() {
                            cx.stop_propagation();
                        }
                    });
                });
            },
        )
        .absolute()
        .inset_0();
        let panel_overlay = cx.entity().downgrade();
        let panel_measurement = gpui_kit::canvas(
            |_, _, _| (),
            move |bounds, _, _, cx| {
                let panel_size = (bounds.size.width / px(1.), bounds.size.height / px(1.));
                let _ = panel_overlay.update(cx, |this, cx| {
                    if this.panel_size != panel_size {
                        let old = this.position;
                        this.panel_size = panel_size;
                        this.clamp_position();
                        if this.position != old {
                            cx.notify();
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let usage = |snapshot: CacheUsageSnapshot| {
            format!(
                "{}p  {:.1}/{:.1} MiB",
                snapshot.pages,
                snapshot.used_bytes as f64 / (1024.0 * 1024.0),
                snapshot.budget_bytes as f64 / (1024.0 * 1024.0),
            )
        };
        let spad = |snapshot: Option<SpadCacheSnapshot>| match snapshot {
            Some(snapshot) => format!(
                "{}p  {:.1}/{:.1} MiB  ·  {}",
                snapshot.pages,
                snapshot.used_bytes as f64 / (1024.0 * 1024.0),
                snapshot.budget_bytes as f64 / (1024.0 * 1024.0),
                snapshot.state,
            ),
            None => "no target".to_owned(),
        };
        let l2 = match self.snapshot.l2_ram {
            L2CacheSnapshot::Current(snapshot) => usage(snapshot),
            L2CacheSnapshot::NotAcquired => "not acquired".to_owned(),
            L2CacheSnapshot::OldGeneration => "old generation".to_owned(),
            L2CacheSnapshot::DifferentBook => "different book".to_owned(),
            L2CacheSnapshot::Failed => "cache unavailable".to_owned(),
        };
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .justify_between()
                .gap(px(8.))
                .child(label)
                .child(value)
        };
        let panel = div()
            .absolute()
            .top(px(self.position.1))
            .left(px(self.position.0))
            .w(px(340.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .p(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(rgba(0xffffff40))
            .bg(rgba(0x111827e8))
            .text_color(rgb(0xffffff))
            .text_size(px(12.))
            .whitespace_nowrap()
            .child(
                div()
                    .cursor_move()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                            this.drag_offset = Some((
                                event.position.x / px(1.) - this.parent_bounds.0 - this.position.0,
                                event.position.y / px(1.) - this.parent_bounds.1 - this.position.1,
                            ));
                            cx.stop_propagation();
                        }),
                    )
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .child("Cache capacity · L1 is a managed estimate, not VRAM"),
            )
            .child(row("L1 Future", usage(self.snapshot.l1_future)))
            .child(row("L1 History", usage(self.snapshot.l1_history)))
            .child(row("L2 RAM", l2))
            .child(row("SPAD Prev", spad(self.snapshot.spad_prev)))
            .child(row("SPAD Next", spad(self.snapshot.spad_next)))
            .child(panel_measurement);
        div().absolute().inset_0().child(measurement).child(panel)
    }
}

fn cached_gpu_frame_revision_for_key(
    key: PageRenderSignatureKey,
    open_generation: u64,
    history_revisions: &HashMap<PageRenderSignatureKey, L1FrameRevision>,
    warmup_revisions: &HashMap<PageRenderSignatureKey, L1FrameRevision>,
) -> Option<L1FrameRevision> {
    history_revisions
        .get(&key)
        .or_else(|| warmup_revisions.get(&key))
        .copied()
        .filter(|revision| revision.open_generation == open_generation)
}

fn spad_request_pending(
    pending_requests: &HashMap<u64, PendingViewerRequest>,
    source: &Path,
    generation: u64,
) -> bool {
    pending_requests.values().any(|request| {
        matches!(
            request,
            PendingViewerRequest::Adjacent {
                kind: AdjacentBooksKind::Spad,
                source: pending_source,
                generation: pending_generation,
            } if *pending_generation == generation
                && crate::util::path_eq::paths_equivalent_for_selection(pending_source, source)
        )
    })
}

fn library_connection_needs_resync(was_connected: bool, connected: bool) -> bool {
    connected && !was_connected
}

pub(super) struct ViewerWindow {
    #[cfg(windows)]
    native_titlebar_colors: Option<(u32, u32)>,
    document: Option<ViewerDocument>,
    window_handle: AnyWindowHandle,
    source: PathBuf,
    l1_frames: L1FrameStore,
    pending_spad_promotions: VecDeque<PendingSpadPromotion>,
    spad_promotion_revision: u64,
    gpu_warmup_input_cache: GpuWarmupInputCache,
    gpu_warmup_failure_revision: u64,
    last_window_rect: Option<(f32, f32, f32, f32)>,
    last_window_maximized: Option<bool>,
    open_error: Option<String>,
    error_notification_task: Option<gpui_kit::Task<()>>,
    #[cfg(debug_assertions)]
    cache_overlay: Option<Entity<ViewerCacheOverlay>>,
    #[cfg(debug_assertions)]
    cache_overlay_task: Option<gpui_kit::Task<()>>,
    gpu_warmup_reconcile_scheduled: Option<GpuWarmupDemandKey>,
    gpu_warmup_reconcile_completed: Option<GpuWarmupDemandKey>,
    focus: FocusHandle,
    dialogs: Entity<ViewerDialogs>,
    canvas: Entity<ViewerCanvas>,
    canvas_retained_image_ids: HashSet<usize>,
    help_visible: bool,
    header: Entity<ViewerHeader>,
    toolbar: Entity<ViewerToolbar>,
    help: Entity<ViewerHelp>,
    settings: SettingsStore,
    app_settings: AppSettings,
    app_settings_revision: Option<(SystemTime, u64)>,
    resources: PerformanceResources,
    external_worker: Arc<ExternalToolWorker>,
    external_active: Option<ExternalToolRunRequest>,
    external_queue: VecDeque<ExternalToolRunRequest>,
    external_feedback: Option<ExternalToolFeedback>,
    external_request_id: u64,
    pub(super) filename_token_selection: HashMap<PathBuf, usize>,
    open_generation: u64,
    document_session_id: u64,
    open_attempt_id: u64,
    next_open_attempt_id: u64,
    pending_open_previous_document: Option<ViewerDocument>,
    pending_open_previous_source: Option<PathBuf>,
    last_display_snapshot: Option<ViewerDisplaySnapshot>,
    retained_book_display: Option<ViewerDisplaySnapshot>,
    delete_start: Option<u32>,
    delete_end: Option<u32>,
    delete_book_dialog_open: bool,
    delete_book_dialog_pending: bool,
    delete_book_choice: ViewerDeleteChoice,
    page_range_dialog_open: bool,
    page_range_delete_choice: PageRangeDeleteChoice,
    page_range_rebuild_in_flight: bool,
    page_range_retry_budget: u8,
    page_range_delete_error: Option<String>,
    pending_page_delete: Option<PendingPageDelete>,
    pending_placeholder_target: Option<u32>,
    pending_placeholder_after: Option<Instant>,
    pending_placeholder_visible: bool,
    wheel_last_at: Option<Instant>,
    wheel_accum: f32,
    ipc_tx: Option<mpsc::Sender<ViewerToLibrary>>,
    ipc_connected: bool,
    ipc_request_id: u64,
    close_after_reading_session: Option<u64>,
    pending_requests: HashMap<u64, PendingViewerRequest>,
    latest_navigation_request: Option<u64>,
    navigation_generation: u64,
    last_navigation_response: Option<BookNavigationResponse>,
    book_navigation_open_in_flight: Option<(u64, u64)>,
    pending_delete_spad_targets: Option<DeleteAndNextSpadTargets>,
    favorite_state: ViewerFavoriteState,
    favorite_state_path: Option<PathBuf>,
    filter_active: Option<bool>,
    active_filter_context_menu: Option<(WeakEntity<PopupMenu>, ViewerContextMenuArgs)>,
    snapshot_only: bool,
    launch_start_page: Option<u32>,
    initial_book_state: Option<ViewerBookState>,
    progress_row: Entity<ViewerProgressRow>,
    _progress_row_subscription: Subscription,
    progress_dragging: bool,
    title_selection_dragging: bool,
    standalone: bool,
    fullscreen_overlay_until: Option<Instant>,
    fullscreen_pointer_near_overlay: bool,
    fullscreen_overlay_timer_generation: u64,
    fullscreen_overlay_timer_scheduled: bool,
    context_menu_dismiss_subscription: Option<Subscription>,
    title_selection_activation_subscription: Option<Subscription>,
    viewport_bounds_subscription: Option<Subscription>,
    viewport_display_subscription: Option<Subscription>,
    presentation_update_subscription: Option<Subscription>,
    presentation_theme_subscription: Option<Subscription>,
    animation_tick_due: Option<Instant>,
    adjacent_prev_path: Option<PathBuf>,
    adjacent_next_path: Option<PathBuf>,
    boundary_preview_title: Option<(u64, String)>,
    boundary_preview_rendered: Option<(u64, PathBuf, Arc<RenderImage>)>,
    image_order_snapshot_applied: bool,
    current_fullscreen: bool,
    fullscreen_target: Option<bool>,
    fullscreen_toggle_pending: bool,
    opened_as_fullscreen: bool,
    active_viewer_dropdown_menu: Option<&'static str>,
    render_followup_scheduled: Option<(u64, u64, u64, u32)>,
    viewport_transition_started_at: Option<Instant>,
    viewport_transition_stability_wake: Option<Instant>,
    target_viewport: (u32, u32),
    full_equivalent_viewport: (u32, u32),
    max_texture_side: u32,
    startup_restore_rect: Option<[f32; 4]>,
    startup_restore_rect_adjustment_attempts: u8,
    startup_outer_position: Option<[f32; 2]>,
    startup_outer_position_adjustment_attempts: u8,
    fullscreen_windowed_rect: Option<[f32; 4]>,
    pending_fullscreen_windowed_rect: Option<[f32; 4]>,
    fullscreen_windowed_rect_adjustment_attempts: u8,
}

impl ViewerWindow {
    #[cfg(debug_assertions)]
    fn cache_overlay_snapshot(&self) -> ViewerCacheOverlaySnapshot {
        let l1_future = CacheUsageSnapshot {
            pages: self
                .l1_frames
                .warmup_frames
                .iter()
                .map(|(key, _)| key.page)
                .collect::<HashSet<_>>()
                .len(),
            used_bytes: self.l1_frames.warmup_frame_bytes,
            budget_bytes: self.l1_frames.warmup_budget_bytes,
        };
        let l1_history = CacheUsageSnapshot {
            pages: self
                .l1_frames
                .history_frames
                .iter()
                .map(|(key, _)| key.page)
                .collect::<HashSet<_>>()
                .len(),
            used_bytes: self.l1_frames.history_frame_bytes,
            budget_bytes: self.l1_frames.history_budget_bytes,
        };
        let (l2_ram, spad_prev, spad_next) = self
            .document
            .as_ref()
            .map(|document| {
                let l2_ram = match document.l2_cache_debug_snapshot() {
                    L2CacheDebugSnapshot::Current {
                        pages,
                        used_bytes,
                        budget_bytes,
                    } => L2CacheSnapshot::Current(CacheUsageSnapshot {
                        pages,
                        used_bytes,
                        budget_bytes,
                    }),
                    L2CacheDebugSnapshot::NotAcquired => L2CacheSnapshot::NotAcquired,
                    L2CacheDebugSnapshot::OldGeneration => L2CacheSnapshot::OldGeneration,
                    L2CacheDebugSnapshot::DifferentBook => L2CacheSnapshot::DifferentBook,
                    L2CacheDebugSnapshot::Failed => L2CacheSnapshot::Failed,
                };
                let spad_snapshot = |forward| {
                    document
                        .spad_cache_debug_snapshot(forward)
                        .map(|snapshot| SpadCacheSnapshot {
                            pages: snapshot.ready_pages,
                            used_bytes: snapshot.used_bytes,
                            budget_bytes: snapshot.budget_bytes,
                            state: snapshot.state,
                        })
                };
                (l2_ram, spad_snapshot(false), spad_snapshot(true))
            })
            .unwrap_or((L2CacheSnapshot::NotAcquired, None, None));
        ViewerCacheOverlaySnapshot {
            l1_future,
            l1_history,
            l2_ram,
            spad_prev,
            spad_next,
        }
    }

    pub(super) fn new(
        launch: LaunchOptions,
        initial: ViewerInitialState,
        startup_placement: ViewerStartupPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ViewerInitialState {
            settings,
            app_settings: app,
            document: mut initial_document,
            resources,
            app_settings_revision,
        } = initial;
        let ViewerStartupPlacement {
            restore_rect: startup_restore_rect,
            outer_position: startup_outer_position,
            fullscreen_windowed_rect,
        } = startup_placement;
        let path = launch
            .startup_select_path
            .clone()
            .expect("Viewer launch requires a positional path");
        let (warmup_budget_mib, history_budget_mib) =
            split_mib_evenly(app.viewer_l1_vram_cache_max_mb);
        let warmup_budget_bytes = mib_to_bytes(warmup_budget_mib);
        let history_budget_bytes = mib_to_bytes(history_budget_mib);
        let (external_tx, external_rx) = mpsc::channel();
        let external_worker =
            Arc::new(ExternalToolWorker::spawn(RepaintNotifier::new(move || {
                let _ = external_tx.send(());
            })));
        let initial_progress_value = if initial_document.page_count <= 1 {
            0.
        } else {
            let max_page = initial_document.page_count.saturating_sub(1) as f32;
            let value = initial_document.current as f32 / max_page * 1000.;
            if initial_document.direction == ReadingDirection::RightToLeft {
                1000. - value
            } else {
                value
            }
        };
        let progress_row_input = ViewerProgressRowInput {
            open_attempt_id: 0,
            fullscreen: window.is_fullscreen(),
            overlay_visible: true,
            seek_enabled: true,
            current: "…".to_owned(),
            progress_value: initial_progress_value,
            current_page_color: crate::gpui_port::theme::color(
                cx,
                crate::gpui_port::theme::UiColor::Foreground,
            ),
            language: app.ui_language,
            page_count: initial_document.page_count,
            visible_pages: initial_document.visible_pages(),
            visible_current: initial_document.visible_current(),
            direction: initial_document.direction,
            has_document: true,
            delete_start: None,
            delete_end: None,
            navigation_target_page: Some(initial_document.current),
            navigation_target_failed: initial_document.current_view_has_error(),
        };
        let progress_row = cx.new(|cx| ViewerProgressRow::new(progress_row_input, cx));
        let progress_row_subscription = cx.subscribe(
            &progress_row,
            |this, _, event: &ViewerProgressRowEvent, cx| match event {
                ViewerProgressRowEvent::DraggingChanged(dragging) => {
                    if this.progress_dragging != *dragging {
                        this.progress_dragging = *dragging;
                        cx.notify();
                    }
                }
                ViewerProgressRowEvent::Seek(value) => {
                    if !this.seek_to_progress(*value, cx) {
                        this.progress_row
                            .update(cx, |row, cx| row.reset_interaction(cx));
                    }
                }
            },
        );
        let initial_dialog_height = (window.viewport_size().height / px(1.) - 16.).max(0.);
        let initial_dialogs_input = ViewerDialogsInput {
            delete_name: path
                .file_stem()
                .or_else(|| path.file_name())
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            delete_viewport_height: initial_dialog_height,
            delete_content_max_height: (initial_dialog_height - 160.).max(0.),
            language: app.ui_language,
            delete_book_dialog_open: false,
            delete_book_choice: ViewerDeleteChoice::DeleteAndNext,
            page_range_dialog_open: false,
            page_range_delete_choice: PageRangeDeleteChoice::Confirm,
            delete_start: None,
            delete_end: None,
            page_range_rebuild_in_flight: false,
            page_range_confirm_enabled: true,
            page_range_delete_error: None,
        };
        let viewer_weak = cx.entity().downgrade();
        let dialogs =
            cx.new(|cx| ViewerDialogs::new(viewer_weak.clone(), initial_dialogs_input, cx));
        let initial_header_input = ViewerHeaderInput {
            book_title: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            page_title: None,
        };
        let header = cx.new(|_| ViewerHeader::new(viewer_weak.clone(), initial_header_input));
        let initial_toolbar_input = ViewerToolbarInput {
            language: app.ui_language,
            fullscreen: window.is_fullscreen(),
            windowed_windows_layout: cfg!(target_os = "windows") && !window.is_fullscreen(),
            show_library_actions: launch.mode != StartupMode::ViewerStandalone,
            interaction_blocked: false,
            favorite_state: ViewerFavoriteState::Unknown,
            favorite_pending: false,
            direction_default_label: tr(
                app.ui_language,
                match app.reading_direction {
                    ReadingDirection::RightToLeft => TextKey::RightOpen,
                    ReadingDirection::LeftToRight => TextKey::LeftOpen,
                },
            )
            .to_owned(),
            direction_is_default: true,
            direction_button_label: String::new(),
            effective_direction: initial_document.direction,
            opposite_direction: match app.reading_direction {
                ReadingDirection::RightToLeft => ReadingDirection::LeftToRight,
                ReadingDirection::LeftToRight => ReadingDirection::RightToLeft,
            },
            opposite_direction_label: String::new(),
            quality_override: None,
            external_buttons: Vec::new(),
            display_spread_setting: Some(initial_document.spread_setting.clone()),
            spread: tr(app.ui_language, TextKey::DisplayModeAuto).to_owned(),
            document_present: true,
            spread_selected: true,
            cover_blank_active: initial_document.cover_blank,
            slideshow_active: false,
            slideshow_interval_secs: 0.5,
        };
        let toolbar = cx.new(|_| {
            ViewerToolbar::new(viewer_weak.clone(), header.clone(), initial_toolbar_input)
        });
        let help = cx.new(|_| {
            ViewerHelp::new(ViewerHelpInput {
                visible: false,
                can_library: false,
                delete_start: None,
                delete_end: None,
                boundary_preview_direction: None,
            })
        });
        let canvas =
            cx.new(|_| ViewerCanvas::new(viewer_weak.clone(), ViewerCanvasInput::default()));
        let initial_viewport = window.viewport_size();
        let initial_width = ((initial_viewport.width / px(1.))
            - if launch.start_fullscreen { 0. } else { 16. })
        .max(1.) as u32;
        let initial_height = if launch.start_fullscreen {
            (initial_viewport.height / px(1.)).max(1.) as u32
        } else {
            ((initial_viewport.height / px(1.))
                - crate::gpui_port::components::TOOLBAR_HEIGHT
                - VIEWER_WINDOW_PROGRESS_HEIGHT)
                .max(1.) as u32
        };
        let target_viewport = (initial_width, initial_height);
        let max_texture_side = resolve_max_texture_side(None);
        let full_equivalent_viewport = window
            .display(cx)
            .map(|display| {
                let size = display.bounds().size;
                (
                    (size.width / px(1.)).max(1.) as u32,
                    (size.height / px(1.)).max(1.) as u32,
                )
            })
            .unwrap_or(target_viewport);
        initial_document.set_max_texture_side(max_texture_side);

        let mut view = Self {
            #[cfg(windows)]
            native_titlebar_colors: None,
            document: None,
            window_handle: window.window_handle(),
            source: path.clone(),
            l1_frames: L1FrameStore::new(warmup_budget_bytes, history_budget_bytes),
            pending_spad_promotions: VecDeque::new(),
            spad_promotion_revision: 0,
            gpu_warmup_input_cache: GpuWarmupInputCache::default(),
            gpu_warmup_failure_revision: 0,
            last_window_rect: None,
            last_window_maximized: None,
            open_error: None,
            error_notification_task: None,
            #[cfg(debug_assertions)]
            cache_overlay: None,
            #[cfg(debug_assertions)]
            cache_overlay_task: None,
            gpu_warmup_reconcile_scheduled: None,
            gpu_warmup_reconcile_completed: None,
            focus: cx.focus_handle(),
            dialogs,
            canvas,
            canvas_retained_image_ids: HashSet::new(),
            help_visible: false,
            header,
            toolbar,
            help,
            settings,
            app_settings_revision,
            app_settings: app.clone(),
            resources,
            external_worker,
            external_active: None,
            external_queue: VecDeque::new(),
            external_feedback: None,
            external_request_id: 1,
            filename_token_selection: HashMap::new(),
            open_generation: 0,
            document_session_id: 1,
            open_attempt_id: 0,
            next_open_attempt_id: 0,
            pending_open_previous_document: None,
            pending_open_previous_source: None,
            last_display_snapshot: None,
            retained_book_display: None,
            delete_start: None,
            delete_end: None,
            delete_book_dialog_open: false,
            delete_book_dialog_pending: false,
            delete_book_choice: ViewerDeleteChoice::DeleteAndNext,
            page_range_dialog_open: false,
            page_range_delete_choice: PageRangeDeleteChoice::Confirm,
            page_range_rebuild_in_flight: false,
            page_range_retry_budget: 0,
            page_range_delete_error: None,
            pending_page_delete: None,
            pending_placeholder_target: None,
            pending_placeholder_after: None,
            pending_placeholder_visible: false,
            wheel_last_at: None,
            wheel_accum: 0.0,
            ipc_tx: None,
            ipc_connected: false,
            ipc_request_id: 0,
            close_after_reading_session: None,
            pending_requests: HashMap::new(),
            latest_navigation_request: None,
            navigation_generation: 0,
            last_navigation_response: None,
            book_navigation_open_in_flight: None,
            pending_delete_spad_targets: None,
            favorite_state: ViewerFavoriteState::Unknown,
            favorite_state_path: Some(path.clone()),
            filter_active: None,
            active_filter_context_menu: None,
            snapshot_only: launch.viewer_snapshot_only_ipc,
            launch_start_page: launch.viewer_start_page,
            initial_book_state: None,
            progress_row,
            _progress_row_subscription: progress_row_subscription,
            progress_dragging: false,
            title_selection_dragging: false,
            standalone: launch.mode == StartupMode::ViewerStandalone,
            fullscreen_overlay_until: None,
            fullscreen_pointer_near_overlay: false,
            fullscreen_overlay_timer_generation: 0,
            fullscreen_overlay_timer_scheduled: false,
            context_menu_dismiss_subscription: None,
            title_selection_activation_subscription: None,
            viewport_bounds_subscription: None,
            viewport_display_subscription: None,
            presentation_update_subscription: None,
            presentation_theme_subscription: None,
            animation_tick_due: None,
            adjacent_prev_path: None,
            adjacent_next_path: None,
            boundary_preview_title: None,
            boundary_preview_rendered: None,
            image_order_snapshot_applied: false,
            current_fullscreen: window.is_fullscreen(),
            fullscreen_target: None,
            fullscreen_toggle_pending: false,
            opened_as_fullscreen: launch.mode == StartupMode::ViewerLibrary
                && launch.start_fullscreen,
            active_viewer_dropdown_menu: None,
            render_followup_scheduled: None,
            viewport_transition_started_at: None,
            viewport_transition_stability_wake: None,
            target_viewport,
            full_equivalent_viewport,
            max_texture_side,
            startup_restore_rect,
            startup_restore_rect_adjustment_attempts: 0,
            startup_outer_position,
            startup_outer_position_adjustment_attempts: 0,
            fullscreen_windowed_rect,
            pending_fullscreen_windowed_rect: None,
            fullscreen_windowed_rect_adjustment_attempts: 0,
        };
        let viewer_focus = view.focus.clone();
        window.defer(cx, move |window, cx| {
            window.activate_window();
            window.focus(&viewer_focus, cx);
        });
        view.listen_external_results(external_rx, cx);
        if let Some(pipe) = launch.pipe_name.clone()
            && let Ok((tx, rx, connection_rx)) = start_viewer_client(pipe)
        {
            view.ipc_tx = Some(tx);
            view.listen_ipc(rx, cx);
            view.listen_ipc_connection(connection_rx, cx);
        }
        let wake_rx = initial_document
            .take_wake_receiver()
            .expect("ViewerLoader wake receiver is present until attached");
        view.document = Some(initial_document);
        view.viewport_bounds_subscription =
            Some(cx.observe_window_bounds(window, |this, window, cx| {
                this.on_window_geometry_changed(window, cx);
            }));
        view.viewport_display_subscription =
            Some(cx.observe_window_display(window, |this, window, cx| {
                if !this.update_document_viewport(window, cx) {
                    this.publish_presentation_inputs_from(window, cx);
                }
            }));
        let viewer_entity = cx.entity();
        view.presentation_update_subscription =
            Some(
                cx.observe_in(&viewer_entity, window, |viewer, _observed, window, cx| {
                    viewer.publish_presentation_inputs(window, cx);
                }),
            );
        view.presentation_theme_subscription =
            Some(cx.observe_global_in::<gpui_kit::component::theme::Theme>(
                window,
                |this, _window, cx| {
                    this.toolbar
                        .update(cx, |toolbar, cx| toolbar.invalidate_theme(cx));
                    this.help.update(cx, |help, cx| help.invalidate_theme(cx));
                    this.dialogs
                        .update(cx, |dialogs, cx| dialogs.invalidate_theme(cx));
                    cx.notify();
                },
            ));
        view.update_document_viewport(window, cx);
        view.reconcile_display_state(cx);
        view.publish_presentation_inputs_from(window, cx);

        view.listen_results(view.document_session_id, wake_rx, cx);
        view.preload_adjacent_books();
        #[cfg(debug_assertions)]
        if std::env::var("RUST_LOG").is_ok_and(|value| {
            let target = crate::app_identity::LOG_TARGET;
            value.contains(&format!("{target}=debug")) || value.contains(&format!("{target}=trace"))
        }) {
            let overlay = cx.new(|cx: &mut Context<ViewerCacheOverlay>| ViewerCacheOverlay {
                snapshot: view.cache_overlay_snapshot(),
                position: (
                    8.,
                    8. + crate::gpui_port::components::TOOLBAR_HEIGHT
                        + if window.is_fullscreen() || view.opened_as_fullscreen {
                            VIEWER_FULLSCREEN_TOP_MARGIN
                        } else {
                            0.
                        },
                ),
                drag_offset: None,
                parent_bounds: (0., 0., f32::MAX, f32::MAX),
                panel_size: (340., 0.),
                _activation: cx.observe_window_activation(window, |this, window, _| {
                    if !window.is_window_active() {
                        this.drag_offset = None;
                    }
                }),
            });
            view.cache_overlay = Some(overlay.clone());
            let viewer = cx.entity().downgrade();
            let overlay = overlay.downgrade();
            view.cache_overlay_task = Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    let snapshot = match viewer.update(cx, |this, _| this.cache_overlay_snapshot())
                    {
                        Ok(snapshot) => snapshot,
                        Err(_) => break,
                    };
                    if overlay
                        .update(cx, |this, cx| {
                            if this.snapshot != snapshot {
                                this.snapshot = snapshot;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let should_close = weak
                .update(cx, |this, cx| this.prepare_close(window, cx))
                .unwrap_or(true);
            if should_close {
                // Keep WM_CLOSE from letting DefWindowProc destroy the HWND
                // before GPUI removes the window and runs its native teardown.
                crate::platform::close_window(window, cx);
            }
            false
        });
        view
    }

    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_with_options(path, None, false, cx);
    }

    fn reload_app_settings_if_changed(&mut self) -> bool {
        let revision = AppSettings::settings_file_revision();
        if self.app_settings_revision == revision {
            return false;
        }
        self.app_settings = AppSettings::load_with_resources(&self.resources);
        self.app_settings_revision = revision;
        true
    }

    fn clear_book_navigation(&mut self) {
        self.latest_navigation_request = None;
        self.last_navigation_response = None;
        self.pending_requests
            .retain(|_, request| !matches!(request, PendingViewerRequest::Navigation { .. }));
    }

    fn begin_explicit_book_change(&mut self) {
        self.navigation_generation = self.navigation_generation.wrapping_add(1).max(1);
        self.book_navigation_open_in_flight = None;
        self.clear_book_navigation();
    }

    fn open_navigation_target(&mut self, context: NavigationOpenContext, cx: &mut Context<Self>) {
        let path = context.path.clone();
        let start_page = context.book_state.start_page.map(|page| page as u32);
        self.open_with_navigation_context(path, start_page, false, Some(context), cx);
    }

    fn open_with_options(
        &mut self,
        path: PathBuf,
        start_page: Option<u32>,
        map_make_skip: bool,
        cx: &mut Context<Self>,
    ) {
        self.begin_explicit_book_change();
        self.open_with_navigation_context(path, start_page, map_make_skip, None, cx);
    }

    fn open_with_navigation_context(
        &mut self,
        path: PathBuf,
        start_page: Option<u32>,
        map_make_skip: bool,
        navigation_context: Option<NavigationOpenContext>,
        cx: &mut Context<Self>,
    ) {
        self.reload_app_settings_if_changed();
        let _ = self.settings.reload_if_changed();
        let book_settings = self.settings.get(&path);
        let settings = self.app_settings.clone();
        let resources = self.resources.clone();
        let performance_settings =
            crate::infra::resolve_performance_settings(&settings, &resources);
        if self.retained_book_display.is_none()
            && self.document.as_ref().is_some_and(|document| {
                !crate::util::path_eq::paths_equivalent_for_selection(&path, &document.path)
                    && self.last_display_snapshot.as_ref().is_some_and(|snapshot| {
                        crate::util::path_eq::paths_equivalent_for_selection(
                            &snapshot.source,
                            &document.path,
                        )
                    })
            })
        {
            let previous_pages = self
                .last_display_snapshot
                .as_ref()
                .map(|snapshot| snapshot.pages.clone());
            if let Some(previous_pages) = previous_pages
                && let Some(snapshot) = self.document.as_ref().and_then(|document| {
                    self.make_display_snapshot(
                        document,
                        &previous_pages,
                        document.leading_cover_blank_spread_for(document.visible_current()),
                        self.app_settings.ui_language,
                    )
                })
            {
                self.last_display_snapshot = Some(snapshot);
            }
            self.retained_book_display = self.last_display_snapshot.clone();
            self.progress_dragging = false;
            self.progress_row
                .update(cx, |row, cx| row.reset_interaction(cx));
        }
        if !self.favorite_state_path.as_ref().is_some_and(|state_path| {
            crate::util::path_eq::paths_equivalent_for_selection(state_path, &path)
        }) {
            self.favorite_state = ViewerFavoriteState::Unknown;
            self.favorite_state_path = Some(path.clone());
        }
        let replacing_document =
            self.document.is_some() || self.pending_open_previous_document.is_some();
        if replacing_document {
            self.cancel_requests_for_generation(self.open_generation);
        } else if !crate::util::path_eq::paths_equivalent_for_selection(&path, &self.source) {
            let stale_viewer_state = self
                .pending_requests
                .iter()
                .filter_map(|(request_id, request)| match request {
                    PendingViewerRequest::ViewerState {
                        path: state_path, ..
                    } if !crate::util::path_eq::paths_equivalent_for_selection(
                        state_path, &path,
                    ) =>
                    {
                        Some(*request_id)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            for request_id in stale_viewer_state {
                self.pending_requests.remove(&request_id);
            }
            self.initial_book_state = None;
        }
        let preload = self
            .document
            .as_ref()
            .map_or_else(Vec::new, |doc| doc.take_spad_ready_pages_for_target(&path));

        let pending_delete_spad_targets = self.pending_delete_spad_targets.take();
        let snapshot_only = self.snapshot_only;
        let prepare_spad_storage = self.ipc_tx.is_some() && !snapshot_only;
        let target_viewport = self.target_viewport;
        let full_equivalent_viewport = self.full_equivalent_viewport;
        let max_texture_side = self.max_texture_side;
        if self.pending_open_previous_document.is_none() {
            self.pending_open_previous_source = Some(self.source.clone());
            self.pending_open_previous_document = self.document.take();
        } else {
            self.document = None;
        }
        let open_attempt_id = navigation_context
            .as_ref()
            .map(|context| context.open_attempt_id)
            .unwrap_or_else(|| self.reserve_open_attempt_id());
        self.open_attempt_id = open_attempt_id;
        if let Some(context) = navigation_context.as_ref() {
            self.book_navigation_open_in_flight = Some((context.request_id, open_attempt_id));
        }
        let opened_path = path.clone();
        self.clear_boundary_preview();
        self.open_error = None;
        self.clear_error_feedback(cx);
        let completion_context = ViewerOpenAttempt {
            open_attempt_id,
            navigation_context: navigation_context.clone(),
            opened_path: opened_path.clone(),
            preload,
            pending_delete_spad_targets,
        };
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = cx
                .background_spawn(async move {
                    {
                        ViewerDocument::open(
                            path,
                            book_settings,
                            ViewerDocumentOpenOptions {
                                direction_default: settings.reading_direction,
                                quality_default: settings.viewer_quality,
                                background_workers: usize::from(
                                    settings.viewer_background_worker_count,
                                ),
                                l2_budget_bytes: usize::from(settings.viewer_rgba_cache_max_mb)
                                    .saturating_mul(1024 * 1024),
                                spad_ram_ratio_percent: performance_settings.spad_ram_ratio_percent,
                                max_texture_side,
                                // An explicit page wins; otherwise honor the saved-position setting.
                                // A correlated Library response can still override before first load.
                                resume_enabled: settings.resume_from_last_reading_position,
                                requested_start_page: start_page,
                                map_make_skip,
                                snapshot_only,
                                prepare_spad_storage,
                            },
                        )
                        .map(|mut document| {
                            document.set_max_texture_side(max_texture_side);
                            document.set_viewport(
                                target_viewport.0,
                                target_viewport.1,
                                full_equivalent_viewport.0,
                                full_equivalent_viewport.1,
                            );
                            document
                        })
                    }
                    .map_err(|e| format!("{e:#}"))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                Self::complete_open_attempt(this, result, completion_context, cx);
            });
        })
        .detach();
    }

    fn complete_open_attempt(
        this: &mut Self,
        result: std::result::Result<ViewerDocument, String>,
        attempt: ViewerOpenAttempt,
        cx: &mut Context<Self>,
    ) {
        let open_attempt_id = attempt.open_attempt_id;
        let navigation_request_id = attempt
            .navigation_context
            .as_ref()
            .map(|context| context.request_id);
        if this.open_attempt_id != open_attempt_id {
            return;
        }
        if attempt
            .navigation_context
            .as_ref()
            .is_some_and(|context| context.navigation_generation != this.navigation_generation)
        {
            return;
        }
        match result {
            Ok(document) => Self::install_opened_document(this, document, attempt, cx),
            Err(error) => Self::restore_after_open_failure(this, error, cx),
        }
        if let Some(request_id) = navigation_request_id {
            if this.book_navigation_open_in_flight == Some((request_id, open_attempt_id)) {
                this.book_navigation_open_in_flight = None;
            }
            if this.latest_navigation_request == Some(request_id) {
                this.latest_navigation_request = None;
            }
        }
        cx.notify();
    }
    fn install_opened_document(
        this: &mut Self,
        mut document: ViewerDocument,
        attempt: ViewerOpenAttempt,
        cx: &mut Context<Self>,
    ) {
        let ViewerOpenAttempt {
            open_attempt_id,
            navigation_context,
            opened_path,
            preload,
            pending_delete_spad_targets,
        } = attempt;
        document.set_max_texture_side(this.max_texture_side);
        let had_previous_document = this.pending_open_previous_document.is_some();
        if had_previous_document {
            if let Some(previous_document) = this.pending_open_previous_document.as_ref() {
                document.inherit_spad_early_start_threshold(previous_document);
            }
            let previous_generation = this.open_generation;
            this.cancel_requests_for_generation(previous_generation);
            this.open_generation = this.open_generation.wrapping_add(1);
        }
        this.document_session_id = this.document_session_id.wrapping_add(1).max(1);
        let session_id = this.document_session_id;
        document.set_spad_session_id(session_id);
        this.pending_open_previous_document.take();
        this.pending_open_previous_source = None;
        this.delete_start = None;
        this.delete_end = None;
        this.delete_book_dialog_open = false;
        this.page_range_dialog_open = false;
        this.page_range_delete_choice = PageRangeDeleteChoice::Confirm;
        this.page_range_rebuild_in_flight = false;
        this.page_range_retry_budget = 0;
        this.page_range_delete_error = None;
        this.pending_page_delete = None;
        this.pending_placeholder_target = None;
        this.pending_placeholder_after = None;
        this.pending_placeholder_visible = false;
        this.wheel_accum = 0.0;
        this.wheel_last_at = None;
        this.clear_boundary_preview();
        this.clear_frame_cache();
        this.pending_spad_promotions.clear();
        this.l1_frames.gpu_upload_failure_attempts.clear();
        this.l1_frames.gpu_upload_terminal_errors.clear();
        if !this.l1_frames.gpu_warmup_upload_failures.is_empty()
            || !this.l1_frames.gpu_warmup_conversion_failures.is_empty()
        {
            this.gpu_warmup_failure_revision = this.gpu_warmup_failure_revision.wrapping_add(1);
        }
        this.l1_frames.gpu_warmup_upload_failures.clear();
        this.l1_frames.gpu_warmup_conversion_failures.clear();
        this.l1_frames.gpu_warmup_conversion_input = None;
        this.adjacent_prev_path = None;
        this.adjacent_next_path = None;
        this.source = opened_path.clone();
        this.animation_tick_due = None;
        let initial_book_state = this.initial_book_state.take();
        if let Some(book_state) = initial_book_state.as_ref()
            && this.launch_start_page.is_none()
            && let Some(page) = book_state.start_page
        {
            document.apply_start_page_before_initial_load(Some(page as u32));
        }
        let spad_hit = !preload.is_empty();
        let mut promoted_pages = if spad_hit {
            document.promote_spad_ready_pages_to_l1_future(
                preload,
                this.target_viewport.0.max(1),
                this.target_viewport.1.max(1),
                this.max_texture_side,
            )
        } else {
            Vec::new()
        };
        let initial_display_pages = document.display_pages();
        let mut pending_promotions = VecDeque::new();
        for promotion in promoted_pages.drain(..) {
            if !initial_display_pages.contains(&promotion.page) {
                pending_promotions.push_back(promotion);
                continue;
            }
            let requirement = document.display_requirement(promotion.page);
            if !promotion
                .render_signature
                .render_signature
                .is_suitable_for(requirement)
            {
                continue;
            }
            if let Ok(image) =
                render_image_shared(Arc::clone(&promotion.frames), this.max_texture_side)
            {
                this.insert_warmup_frame(
                    image,
                    L1FrameRevision {
                        open_generation: this.open_generation,
                        content_revision: promotion.content_revision,
                    },
                    promotion.render_signature,
                );
            }
        }
        let gpu_cache_hits = this.gpu_cache_hits_for_display(&document);
        document.enqueue_visible_and_neighbors_with_gpu_cache_hits(&gpu_cache_hits);
        document.start_initial_load(&gpu_cache_hits);
        this.pending_spad_promotions = pending_promotions
            .into_iter()
            .map(|promotion| PendingSpadPromotion {
                promotion,
                document_session_id: session_id,
                open_generation: this.open_generation,
            })
            .collect();
        this.spad_promotion_revision = this.spad_promotion_revision.wrapping_add(1);
        let wake_rx = document
            .take_wake_receiver()
            .expect("ViewerLoader wake receiver is present until attached");
        this.document = Some(document);
        this.open_error = None;
        this.reconcile_display_state(cx);
        this.listen_results(session_id, wake_rx, cx);
        if let Some(context) = navigation_context.as_ref() {
            let _ = this.send_ipc(ViewerToLibrary::BookNavigationLanded {
                request_id: context.request_id,
                target_request_id: context.target_request_id,
                open_attempt_id,
                generation: this.open_generation,
                path: opened_path.clone(),
            });
        }
        if let Some(targets) = pending_delete_spad_targets {
            let prev_layout_settings = targets
                .prev
                .as_ref()
                .map(|book| this.adjacent_spad_layout_settings(book));
            let next_layout_settings = targets
                .next
                .as_ref()
                .map(|book| this.adjacent_spad_layout_settings(book));
            this.adjacent_prev_path = targets.prev.as_ref().map(|book| book.path.clone());
            this.adjacent_next_path = targets.next.as_ref().map(|book| book.path.clone());
            if let Some(document) = this.document.as_mut() {
                document.configure_spad_targets(
                    targets.prev,
                    targets.next,
                    prev_layout_settings,
                    next_layout_settings,
                    None,
                );
            }
        } else {
            this.preload_adjacent_books();
        }
    }

    fn restore_after_open_failure(this: &mut Self, error: String, cx: &mut Context<Self>) {
        this.source = this
            .pending_open_previous_source
            .take()
            .unwrap_or_else(|| this.source.clone());
        if let Some(snapshot) = this.retained_book_display.as_ref().filter(|snapshot| {
            crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, &this.source)
        }) {
            this.favorite_state = snapshot.favorite_state;
            this.favorite_state_path = Some(snapshot.source.clone());
        } else if !this.favorite_state_path.as_ref().is_some_and(|state_path| {
            crate::util::path_eq::paths_equivalent_for_selection(state_path, &this.source)
        }) {
            this.favorite_state = ViewerFavoriteState::Unknown;
            this.favorite_state_path = Some(this.source.clone());
        }
        this.document = this.pending_open_previous_document.take();
        if this.document.is_some() {
            if let Some(document) = this.document.as_mut() {
                let _ = document.poll();
            }
            this.enqueue_document_visible_and_neighbors(cx);
            this.schedule_gpu_warmup_reconcile(cx);
        }
        if this.document.is_none() {
            this.open_error = Some(error);
        } else {
            this.open_error = None;
            this.show_error_feedback(
                format!(
                    "{}: {error}",
                    tr(this.app_settings.ui_language, TextKey::ErrorTitle)
                ),
                cx,
            );
        }
    }
    fn show_error_feedback(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        self.error_notification_task.take();
        let window_handle = self.window_handle;
        self.error_notification_task = Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
            if cx
                .update_window(window_handle, |_, window, cx| {
                    window.push_notification(
                        Notification::error(message)
                            .id::<ViewerErrorNotification>()
                            .autohide(false),
                        cx,
                    );
                })
                .is_err()
            {
                return;
            }
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                window.remove_notification::<ViewerErrorNotification>(cx);
            });
        }));
        cx.notify();
    }

    fn clear_error_feedback(&mut self, cx: &mut Context<Self>) {
        if self.error_notification_task.take().is_none() {
            return;
        }
        let window_handle = self.window_handle;
        self.error_notification_task = Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
            let _ = cx.update_window(window_handle, |_, window, cx| {
                window.remove_notification::<ViewerErrorNotification>(cx);
            });
        }));
    }

    fn clear_history_and_warmup_frames(&mut self) {
        while let Some((_, image)) = self.l1_frames.history_frames.pop_lru() {
            self.l1_frames.pending_frame_drops.push(image);
        }
        while let Some((_, image)) = self.l1_frames.warmup_frames.pop_lru() {
            self.l1_frames.pending_frame_drops.push(image);
        }
        self.l1_frames.pending_frame_drops.extend(
            self.l1_frames
                .visible_oversize_frames
                .drain()
                .map(|(_, (_, image))| image),
        );
        self.l1_frames.pending_frame_drops.extend(
            self.l1_frames
                .unkeyed_visible_frames
                .drain()
                .filter_map(|(_, fallback)| fallback.image),
        );
        self.l1_frames.pending_frame_drops.extend(
            self.l1_frames
                .animation_visible_frames
                .drain()
                .map(|(_, (_, image))| image),
        );
        self.l1_frames.history_frame_cost.clear();
        self.l1_frames.history_frame_revision.clear();
        self.l1_frames.history_frame_bytes = 0;
        self.l1_frames.warmup_frame_cost.clear();
        self.l1_frames.warmup_frame_revision.clear();
        self.l1_frames.warmup_frame_bytes = 0;
        self.l1_frames.history_entry_snapshots.clear();
        self.l1_frames.warmup_entry_snapshots.clear();
        self.l1_frames.painted_warmup_image_ids.clear();
        self.gpu_warmup_input_cache = GpuWarmupInputCache::default();
    }

    fn clear_frame_cache(&mut self) {
        self.clear_history_and_warmup_frames();
        if let Some((_, _, image)) = self.boundary_preview_rendered.take() {
            self.l1_frames.pending_frame_drops.push(image);
        }
    }

    fn remove_history_frame_key(&mut self, key: PageRenderSignatureKey) {
        self.l1_frames.history_frame_revision.remove(&key);
        if let Some(image) = self.l1_frames.history_frames.pop(&key) {
            self.l1_frames.pending_frame_drops.push(image);
        }
        if let Some(bytes) = self.l1_frames.history_frame_cost.remove(&key) {
            self.l1_frames.history_frame_bytes =
                self.l1_frames.history_frame_bytes.saturating_sub(bytes);
        }
        Self::remove_texture_entry_snapshot(&mut self.l1_frames.history_entry_snapshots, key);
    }

    fn remove_warmup_frame_key(&mut self, key: PageRenderSignatureKey) {
        self.l1_frames.warmup_frame_revision.remove(&key);
        if let Some(image) = self.l1_frames.warmup_frames.pop(&key) {
            self.l1_frames.painted_warmup_image_ids.remove(&image.id.0);
            self.l1_frames.pending_frame_drops.push(image);
        }
        if let Some(bytes) = self.l1_frames.warmup_frame_cost.remove(&key) {
            self.l1_frames.warmup_frame_bytes =
                self.l1_frames.warmup_frame_bytes.saturating_sub(bytes);
        }
        Self::remove_texture_entry_snapshot(&mut self.l1_frames.warmup_entry_snapshots, key);
    }

    fn take_warmup_frame(
        &mut self,
        key: PageRenderSignatureKey,
    ) -> Option<(Arc<RenderImage>, Option<L1FrameRevision>)> {
        let image = self.l1_frames.warmup_frames.pop(&key)?;
        self.l1_frames.painted_warmup_image_ids.remove(&image.id.0);
        let bytes = self
            .l1_frames
            .warmup_frame_cost
            .remove(&key)
            .unwrap_or_default();
        let revision = self.l1_frames.warmup_frame_revision.remove(&key);
        self.l1_frames.warmup_frame_bytes = self.l1_frames.warmup_frame_bytes.saturating_sub(bytes);
        Self::remove_texture_entry_snapshot(&mut self.l1_frames.warmup_entry_snapshots, key);

        Some((image, revision))
    }

    fn best_cached_frame_key(
        document: &ViewerDocument,
        open_generation: u64,
        frames: &LruCache<PageRenderSignatureKey, Arc<RenderImage>>,
        costs: &HashMap<PageRenderSignatureKey, usize>,
        revisions: &HashMap<PageRenderSignatureKey, L1FrameRevision>,
        page: u32,
        requirement: DisplayRequirement,
    ) -> Option<PageRenderSignatureKey> {
        frames
            .iter()
            .filter_map(|(key, _)| {
                if key.page != page {
                    return None;
                }
                let revision = revisions.get(key)?;
                if revision.open_generation != open_generation
                    || document
                        .frame_content_revision(*key)
                        .is_some_and(|current| current != revision.content_revision)
                {
                    return None;
                }
                let rank = page_render_signature_rank(
                    key.page,
                    key.render_signature,
                    page,
                    requirement,
                    costs.get(key).copied().unwrap_or_default(),
                )?;
                Some((rank, *key))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, key)| key)
    }

    fn viewer_frame_revision(&self, page: u32) -> Option<L1FrameRevision> {
        self.viewer_frame_revision_for_document(self.document.as_ref()?, page)
    }

    fn viewer_frame_revision_for_document(
        &self,
        document: &ViewerDocument,
        page: u32,
    ) -> Option<L1FrameRevision> {
        let key = document.display_frame_signature(page)?;
        self.frame_revision_for_key(document, key)
    }

    fn frame_revision_for_key(
        &self,
        document: &ViewerDocument,
        key: PageRenderSignatureKey,
    ) -> Option<L1FrameRevision> {
        document
            .frame_content_revision(key)
            .map(|content_revision| L1FrameRevision {
                open_generation: self.open_generation,
                content_revision,
            })
            .or_else(|| {
                cached_gpu_frame_revision_for_key(
                    key,
                    self.open_generation,
                    &self.l1_frames.history_frame_revision,
                    &self.l1_frames.warmup_frame_revision,
                )
            })
            .or_else(|| {
                self.l1_frames
                    .visible_oversize_frames
                    .get(&key)
                    .map(|(revision, _)| *revision)
                    .filter(|revision| revision.open_generation == self.open_generation)
            })
    }

    fn has_suitable_cached_frame(&self, document: &ViewerDocument, page: u32) -> bool {
        if document.is_animated_page(page) {
            // A static L1 image must not satisfy an animated page's playback
            // requirement. The decoded animation frame is what makes this
            // page ready for a display commit.
            return document.animation_frame(page).is_some();
        }
        let requirement = document.display_requirement(page);
        Self::best_cached_frame_key(
            document,
            self.open_generation,
            &self.l1_frames.history_frames,
            &self.l1_frames.history_frame_cost,
            &self.l1_frames.history_frame_revision,
            page,
            requirement,
        )
        .is_some()
            || Self::best_cached_frame_key(
                document,
                self.open_generation,
                &self.l1_frames.warmup_frames,
                &self.l1_frames.warmup_frame_cost,
                &self.l1_frames.warmup_frame_revision,
                page,
                requirement,
            )
            .is_some()
            || self
                .l1_frames
                .visible_oversize_frames
                .iter()
                .any(|(key, (cached_revision, _))| {
                    key.page == page
                        && cached_revision.open_generation == self.open_generation
                        && document.display_frame_signature(page) == Some(*key)
                        && document
                            .frame_content_revision(*key)
                            .is_none_or(|current| current == cached_revision.content_revision)
                })
    }

    fn gpu_cache_hits_for_display(&self, document: &ViewerDocument) -> Vec<u32> {
        let pages = document.display_pages();
        if pages.is_empty() {
            return Vec::new();
        }
        pages
            .iter()
            .copied()
            .filter(|page| self.has_suitable_cached_frame(document, *page))
            .collect::<Vec<_>>()
    }

    fn enqueue_document_visible_and_neighbors(&mut self, cx: &mut Context<Self>) -> bool {
        let gpu_cache_hits = self
            .document
            .as_ref()
            .map(|document| self.gpu_cache_hits_for_display(document))
            .unwrap_or_default();
        self.enqueue_document_visible_and_neighbors_with_cache_hits(&gpu_cache_hits, cx)
    }

    fn enqueue_document_visible_and_neighbors_with_cache_hits(
        &mut self,
        gpu_cache_hits: &[u32],
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(document) = self.document.as_mut() {
            document.enqueue_visible_and_neighbors_with_gpu_cache_hits(gpu_cache_hits);
        }
        self.reconcile_display_state(cx)
    }

    fn insert_history_frame(
        &mut self,
        image: Arc<RenderImage>,
        revision: L1FrameRevision,
        key: PageRenderSignatureKey,
    ) -> Arc<RenderImage> {
        let bytes = render_image_byte_cost(&image);
        self.remove_warmup_frame_key(key);
        self.remove_history_frame_key(key);
        if bytes > self.l1_frames.history_budget_bytes {
            return image;
        }
        if let Some((_, replaced)) = self.l1_frames.history_frames.push(key, image.clone()) {
            self.l1_frames.pending_frame_drops.push(replaced);
        }
        self.l1_frames.history_frame_cost.insert(key, bytes);
        self.l1_frames.history_frame_revision.insert(key, revision);
        self.l1_frames.history_frame_bytes =
            self.l1_frames.history_frame_bytes.saturating_add(bytes);
        Self::insert_texture_entry_snapshot(
            &mut self.l1_frames.history_entry_snapshots,
            key,
            bytes,
        );
        while self.l1_frames.history_frame_bytes > self.l1_frames.history_budget_bytes
            && self.l1_frames.history_frames.len() > 1
        {
            let Some((evicted, image)) = self.l1_frames.history_frames.pop_lru() else {
                break;
            };
            let evicted_bytes = self
                .l1_frames
                .history_frame_cost
                .remove(&evicted)
                .unwrap_or_default();
            self.l1_frames.history_frame_bytes = self
                .l1_frames
                .history_frame_bytes
                .saturating_sub(evicted_bytes);
            self.l1_frames.history_frame_revision.remove(&evicted);
            Self::remove_texture_entry_snapshot(
                &mut self.l1_frames.history_entry_snapshots,
                evicted,
            );
            self.l1_frames.pending_frame_drops.push(image);
        }
        image
    }

    fn touch_visible_history_frames(&mut self, pages: &[u32]) {
        let keys = pages
            .iter()
            .filter_map(|page| {
                let document = self.document.as_ref()?;
                let requirement = document.display_requirement(*page);
                Self::best_cached_frame_key(
                    document,
                    self.open_generation,
                    &self.l1_frames.history_frames,
                    &self.l1_frames.history_frame_cost,
                    &self.l1_frames.history_frame_revision,
                    *page,
                    requirement,
                )
            })
            .collect::<Vec<_>>();
        for key in keys {
            let _ = self.l1_frames.history_frames.get(&key);
            Self::touch_texture_entry_snapshot(&mut self.l1_frames.history_entry_snapshots, key);
        }
    }

    fn insert_warmup_frame(
        &mut self,
        image: Arc<RenderImage>,
        revision: L1FrameRevision,
        key: PageRenderSignatureKey,
    ) {
        let bytes = render_image_byte_cost(&image);
        if bytes > self.l1_frames.warmup_budget_bytes {
            self.l1_frames.painted_warmup_image_ids.remove(&image.id.0);
            self.l1_frames.pending_frame_drops.push(image);
            return;
        }
        self.remove_warmup_frame_key(key);
        while self.l1_frames.warmup_frame_bytes.saturating_add(bytes)
            > self.l1_frames.warmup_budget_bytes
        {
            let Some((evicted, old_image)) = self.l1_frames.warmup_frames.pop_lru() else {
                break;
            };
            self.l1_frames
                .painted_warmup_image_ids
                .remove(&old_image.id.0);
            let evicted_bytes = self
                .l1_frames
                .warmup_frame_cost
                .remove(&evicted)
                .unwrap_or_default();
            self.l1_frames.warmup_frame_revision.remove(&evicted);
            self.l1_frames.warmup_frame_bytes = self
                .l1_frames
                .warmup_frame_bytes
                .saturating_sub(evicted_bytes);
            Self::remove_texture_entry_snapshot(
                &mut self.l1_frames.warmup_entry_snapshots,
                evicted,
            );
            self.l1_frames.pending_frame_drops.push(old_image);
        }
        if let Some((_, replaced)) = self.l1_frames.warmup_frames.push(key, image) {
            self.l1_frames.pending_frame_drops.push(replaced);
        }
        self.l1_frames.warmup_frame_cost.insert(key, bytes);
        self.l1_frames.warmup_frame_revision.insert(key, revision);
        self.l1_frames.warmup_frame_bytes = self.l1_frames.warmup_frame_bytes.saturating_add(bytes);
        Self::insert_texture_entry_snapshot(&mut self.l1_frames.warmup_entry_snapshots, key, bytes);
    }

    fn remove_texture_entry_snapshot(
        snapshots: &mut Vec<GpuTextureEntrySnapshot>,
        key: PageRenderSignatureKey,
    ) {
        snapshots.retain(|snapshot| snapshot.key != key);
    }

    fn insert_texture_entry_snapshot(
        snapshots: &mut Vec<GpuTextureEntrySnapshot>,
        key: PageRenderSignatureKey,
        bytes: usize,
    ) {
        Self::remove_texture_entry_snapshot(snapshots, key);
        snapshots.insert(
            0,
            GpuTextureEntrySnapshot {
                key,
                page: key.page,
                bytes,
            },
        );
    }

    fn touch_texture_entry_snapshot(
        snapshots: &mut Vec<GpuTextureEntrySnapshot>,
        key: PageRenderSignatureKey,
    ) {
        let Some(index) = snapshots.iter().position(|snapshot| snapshot.key == key) else {
            return;
        };
        if index != 0 {
            let snapshot = snapshots.remove(index);
            snapshots.insert(0, snapshot);
        }
    }

    fn release_pending_frame_images(&mut self, window: &mut Window) {
        let mut seen = HashSet::new();
        let mut deferred = Vec::new();
        for image in self.l1_frames.pending_frame_drops.drain(..) {
            if !seen.insert(image.id.0) {
                continue;
            }
            let pinned = self.canvas_retained_image_ids.contains(&image.id.0)
                || self
                    .last_display_snapshot
                    .iter()
                    .chain(self.retained_book_display.iter())
                    .any(|snapshot| {
                        snapshot.pages.iter().any(|page| {
                            page.image
                                .as_ref()
                                .is_some_and(|displayed| displayed.id == image.id)
                        })
                    });
            if pinned {
                deferred.push(image);
            } else {
                let _ = window.drop_image(image);
            }
        }
        self.l1_frames.pending_frame_drops = deferred;
    }

    fn discard_unkeyed_visible_frame(&mut self, page: u32) {
        if let Some(fallback) = self.take_unkeyed_visible_frame(page)
            && let Some(image) = fallback.image
        {
            self.l1_frames.pending_frame_drops.push(image);
        }
    }

    fn discard_animation_visible_frame(&mut self, page: u32) {
        if let Some((_, image)) = self.l1_frames.animation_visible_frames.remove(&page) {
            self.l1_frames.pending_frame_drops.push(image);
        }
    }

    fn take_unkeyed_visible_frame(&mut self, page: u32) -> Option<UnkeyedVisibleFrame> {
        self.l1_frames.unkeyed_visible_frames.remove(&page)
    }

    fn prune_visible_oversize_frames(&mut self, visible_pages: &[u32], window: &mut Window) {
        let active = visible_pages
            .iter()
            .filter_map(|page| {
                let document = self.document.as_ref()?;
                Some((
                    document.display_frame_signature(*page)?,
                    self.viewer_frame_revision(*page)?,
                ))
            })
            .collect::<HashSet<_>>();
        let cached = std::mem::take(&mut self.l1_frames.visible_oversize_frames);
        for (key, (revision, image)) in cached {
            if active.contains(&(key, revision)) {
                self.l1_frames
                    .visible_oversize_frames
                    .insert(key, (revision, image));
            } else {
                self.l1_frames.pending_frame_drops.push(image);
            }
        }
        let current_frames = visible_pages
            .iter()
            .filter_map(|page| Some((*page, self.document.as_ref()?.display_frames(*page)?)))
            .collect::<HashMap<_, _>>();
        let cached = std::mem::take(&mut self.l1_frames.unkeyed_visible_frames);
        for (page, fallback) in cached {
            let still_visible = current_frames
                .get(&page)
                .is_some_and(|frames| fallback.frames.ptr_eq(&Arc::downgrade(frames)));
            if still_visible {
                self.l1_frames.unkeyed_visible_frames.insert(page, fallback);
            } else if let Some(image) = fallback.image {
                self.l1_frames.pending_frame_drops.push(image);
            }
        }
        let active_animations = visible_pages
            .iter()
            .filter_map(|page| {
                let document = self.document.as_ref()?;
                document.animation_frame(*page)?;
                Some((
                    *page,
                    AnimationVisibleFrameKey {
                        open_generation: self.open_generation,
                        document_session_id: self.document_session_id,
                        document_generation: document.generation,
                        page_revision: document.page_revision(*page),
                        animation_revision: document.animation_revision(*page)?,
                        viewport: self.target_viewport,
                        max_texture_side: self.max_texture_side,
                    },
                ))
            })
            .collect::<HashMap<_, _>>();
        let cached = std::mem::take(&mut self.l1_frames.animation_visible_frames);
        for (page, (key, image)) in cached {
            if active_animations.get(&page) == Some(&key) {
                self.l1_frames
                    .animation_visible_frames
                    .insert(page, (key, image));
            } else {
                self.l1_frames.pending_frame_drops.push(image);
            }
        }
        self.release_pending_frame_images(window);
    }

    fn preload_adjacent_books(&mut self) {
        if !self.has_library_capabilities() {
            self.adjacent_prev_path = None;
            self.adjacent_next_path = None;
            return;
        }
        if spad_request_pending(&self.pending_requests, &self.source, self.open_generation) {
            return;
        }
        let request_id = self.next_request_id();
        self.send_ipc(ViewerToLibrary::RequestAdjacentBooks {
            request_id,
            kind: AdjacentBooksKind::Spad,
        });
    }

    fn clear_boundary_preview(&mut self) {
        let request_ids = [
            self.document
                .as_ref()
                .and_then(ViewerDocument::boundary_preview_request_id),
            self.pending_open_previous_document
                .as_ref()
                .and_then(ViewerDocument::boundary_preview_request_id),
        ];
        for request_id in request_ids.into_iter().flatten() {
            self.pending_requests.remove(&request_id);
        }
        if let Some(document) = self.document.as_mut() {
            document.close_boundary_preview();
        }
        if let Some(document) = self.pending_open_previous_document.as_mut() {
            document.close_boundary_preview();
        }
        self.clear_boundary_preview_render_state();
    }

    fn clear_boundary_preview_render_state(&mut self) {
        self.boundary_preview_title = None;
        if let Some((_, _, image)) = self.boundary_preview_rendered.take() {
            self.l1_frames.pending_frame_drops.push(image);
        }
    }

    fn begin_boundary_preview(&mut self, direction: isize, cx: &mut Context<Self>) {
        if !self.has_library_capabilities() {
            self.clear_boundary_preview();
            return;
        }
        let direction = if direction > 0 {
            BoundaryPreviewDirection::Next
        } else {
            BoundaryPreviewDirection::Previous
        };
        if self.document.as_ref().is_some_and(|document| {
            document.boundary_preview_direction() == Some(direction)
                && document.boundary_preview_request_id().is_some()
        }) {
            return;
        }
        if let Some(request_id) = self
            .document
            .as_ref()
            .and_then(ViewerDocument::boundary_preview_request_id)
        {
            self.pending_requests.remove(&request_id);
        }
        self.clear_boundary_preview_render_state();
        let Some(document) = self.document.as_mut() else {
            return;
        };
        document.begin_boundary_preview(direction);
        if !document.boundary_preview_needs_request() {
            return;
        }
        let request_id = self.next_request_id();
        let sent = self.send_ipc(ViewerToLibrary::RequestAdjacentBooks {
            request_id,
            kind: AdjacentBooksKind::BoundaryPreview,
        });
        if !sent || !self.pending_requests.contains_key(&request_id) {
            self.clear_boundary_preview();
        } else if let Some(document) = self.document.as_mut() {
            document.boundary_preview_mark_request_sent(request_id);
        }
        cx.notify();
    }

    fn load_boundary_preview_thumbnail(
        &mut self,
        request_id: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(book) = self
            .document
            .as_ref()
            .and_then(ViewerDocument::boundary_preview_ready_book)
            .filter(|book| book.path.as_ref() == path.as_path())
            .cloned()
        else {
            if self
                .document
                .as_mut()
                .is_some_and(|document| document.boundary_preview_clear_if_matches(request_id))
            {
                self.clear_boundary_preview_render_state();
            }
            cx.notify();
            return;
        };
        let file_size = book.size;
        let modified = book.modified;
        let book_id = book.id;
        self.boundary_preview_title = Some((
            request_id,
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        ));
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let path_for_load = path.clone();
            let image = cx
                .background_spawn(async move {
                    let cache = crate::infra::cache::open_thumb_cache()?;
                    let bytes = cache.get_thumb(&book_id, file_size, Some(modified))?;
                    let decoded = crate::infra::image::decode::decode_webp(&bytes).ok()?;
                    let frame = gpui_frame(decoded, 0).ok()?;
                    Some(Arc::new(RenderImage::new(vec![frame])))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let request_matches = this.document.as_ref().is_some_and(|document| {
                    document.boundary_preview_request_id() == Some(request_id)
                        && document
                            .boundary_preview_ready_book()
                            .is_some_and(|book| book.path.as_ref() == path_for_load.as_path())
                });
                if !request_matches {
                    return;
                }
                if let Some(image) = image {
                    let ready = this.document.as_mut().is_some_and(|document| {
                        document.boundary_preview_set_thumbnail(request_id)
                    });
                    if ready {
                        this.boundary_preview_rendered = Some((request_id, path_for_load, image));
                        cx.notify();
                    } else {
                        this.l1_frames.pending_frame_drops.push(image);
                    }
                } else {
                    this.clear_boundary_preview();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn adjacent_spad_layout_settings(&self, book: &AdjacentBook) -> SpadTargetLayoutSettings {
        let book_settings = self.settings.get(&book.path);
        SpadTargetLayoutSettings {
            spread_setting: book_settings.spread_mode,
            cover_blank: book_settings.cover_blank,
            quality: book_settings
                .quality_override
                .unwrap_or(self.app_settings.viewer_quality),
        }
    }

    fn listen_results(&mut self, session_id: u64, rx: mpsc::Receiver<()>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            loop {
                let (returned, signal) = cx
                    .background_spawn(async move {
                        let signal = receiver.recv();
                        (receiver, signal)
                    })
                    .await;
                receiver = returned;
                if signal.is_err() {
                    break;
                }
                let status = weak.update(cx, |this, cx| {
                    if this.document_session_id != session_id {
                        return false;
                    }
                    let poll_outcome = {
                        let Some(doc) = this.document.as_mut() else {
                            return this.pending_open_previous_document.is_some();
                        };
                        doc.poll()
                    };
                    let requeue_visible = poll_outcome.requeue_visible;
                    let updated = poll_outcome.changed;
                    let animation_recheck = poll_outcome.animation_recheck;
                    let failed_visible_display = poll_outcome.display_error
                        || this.document.as_ref().is_some_and(|doc| {
                            doc.display_pages()
                                .iter()
                                .any(|page| doc.errors.contains_key(page))
                        });
                    if failed_visible_display {
                        this.stop_slideshow();
                    }
                    let display_committed = if requeue_visible {
                        this.enqueue_document_visible_and_neighbors(cx)
                    } else {
                        this.reconcile_display_state(cx)
                    };
                    if animation_recheck {
                        this.advance_visible_animations(cx);
                    }
                    this.schedule_gpu_warmup_reconcile(cx);
                    let image_refreshed = updated && this.refresh_committed_display_images();
                    if !display_committed
                        && image_refreshed
                        && let Some(document) = this.document.as_mut()
                        && document.displayed_current == Some(document.current)
                        && !document.visible_commit_pending()
                        && !document.has_pending_interactive_display()
                    {
                        document.start_visible_animation_streams_if_inactive();
                    }
                    if updated && (!display_committed || image_refreshed) {
                        cx.notify();
                    }
                    true
                });
                if !matches!(status, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn has_library_capabilities(&self) -> bool {
        !self.standalone && !self.snapshot_only && self.ipc_connected && self.ipc_tx.is_some()
    }

    fn can_delete_page_range(&self) -> bool {
        self.retained_book_display.is_none()
            && !self.slideshow_active()
            && self.has_library_capabilities()
            && self.document.as_ref().is_some_and(|doc| {
                matches!(
                    crate::infra::archive::book_source_kind(doc.path()),
                    crate::infra::archive::BookSourceKind::Zip
                        | crate::infra::archive::BookSourceKind::Rar
                )
            })
    }

    fn can_use_library_filter(&self) -> bool {
        self.retained_book_display.is_none()
            && !self.standalone
            && !self.snapshot_only
            && self.ipc_connected
            && self.ipc_tx.is_some()
    }

    fn fullscreen_top_hover_end() -> f32 {
        (VIEWER_FULLSCREEN_TOP_MARGIN + 38.0 + VIEWER_FULLSCREEN_HOVER_PADDING)
            .max(VIEWER_FULLSCREEN_BOTTOM_REGION)
    }

    fn can_set_cover(&self) -> bool {
        self.retained_book_display.is_none()
            && !self.slideshow_active()
            && self.ipc_connected
            && self.ipc_tx.is_some()
            && !self.standalone
    }

    fn apply_image_order_snapshot(
        &mut self,
        snapshot: &ImageOrderSnapshot,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.image_order_snapshot_applied
            || !snapshot.folder.is_dir()
            || !snapshot.start_image.is_file()
            || !crate::util::path_eq::paths_equivalent_for_selection(&self.source, &snapshot.folder)
            || snapshot.ordered_images.is_empty()
            || !snapshot.start_image.parent().is_some_and(|parent| {
                crate::util::path_eq::paths_equivalent_for_selection(parent, &snapshot.folder)
            })
        {
            return false;
        }
        let folder_key = crate::util::path_eq::normalize_path_for_override(&snapshot.folder);
        let mut seen = HashSet::with_capacity(snapshot.ordered_images.len());
        let mut start_page = None;
        for (index, path) in snapshot.ordered_images.iter().enumerate() {
            if !path.is_file()
                || !crate::util::archive_path::is_supported_image_path(path)
                || !path.parent().is_some_and(|parent| {
                    crate::util::path_eq::normalize_path_for_override(parent) == folder_key
                })
            {
                return false;
            }
            let key = crate::util::path_eq::normalize_path_for_override(path);
            if !seen.insert(key.clone()) {
                return false;
            }
            if key == crate::util::path_eq::normalize_path_for_override(&snapshot.start_image) {
                start_page = Some(index as u32);
            }
        }
        let Some(start_page) = start_page else {
            return false;
        };
        if FolderImageReader::install_viewer_order_override(
            &snapshot.folder,
            snapshot.ordered_images.clone(),
        )
        .is_err()
        {
            return false;
        }
        self.image_order_snapshot_applied = true;
        self.launch_start_page = Some(start_page);
        self.initial_book_state = None;
        self.open_with_options(snapshot.folder.clone(), Some(start_page), false, cx);
        true
    }

    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prepare_close(window, cx) {
            crate::platform::close_window(window, cx);
        }
    }

    fn prepare_close(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(request_id) = self.close_after_reading_session {
            return !self.pending_requests.contains_key(&request_id);
        }
        if !self.has_library_capabilities() {
            return true;
        }
        if !self.begin_reading_session_close_wait(cx) {
            return true;
        }
        false
    }

    fn begin_reading_session_close_wait(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(request_id) = self.notify_reading_session() else {
            return false;
        };
        self.close_after_reading_session = Some(request_id);
        let weak = cx.entity().downgrade();
        let window_handle = self.window_handle;
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.close_after_reading_session == Some(request_id) {
                    this.close_after_reading_session = None;
                    let _ = cx.update_window(window_handle, |_, window, app| {
                        crate::platform::close_window(window, app)
                    });
                }
            });
        })
        .detach();
        true
    }

    fn enter_boundary_preview(&mut self, cx: &mut Context<Self>) {
        if self.current_fullscreen || self.slideshow_active() {
            cx.notify();
            return;
        }
        let Some((direction, request_id, path)) = self.document.as_ref().and_then(|document| {
            let view = document.boundary_preview_ready_view()?;
            Some((
                view.direction,
                document.boundary_preview_request_id()?,
                view.book.path.to_path_buf(),
            ))
        }) else {
            return;
        };
        let ready = self.boundary_preview_rendered.as_ref().is_some_and(
            |(rendered_id, rendered_path, _)| *rendered_id == request_id && rendered_path == &path,
        );
        if !ready {
            return;
        }
        self.clear_boundary_preview();
        self.adjacent_book(
            if direction == BoundaryPreviewDirection::Next {
                1
            } else {
                -1
            },
            cx,
        );
    }

    fn begin_fullscreen_transition(
        &mut self,
        was_fullscreen: bool,
        is_fullscreen: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_boundary_preview();
        if was_fullscreen != is_fullscreen {
            self.invalidate_fullscreen_overlay_expiry();
        }
        let transition_started = Instant::now();
        self.viewport_transition_started_at = Some(transition_started);
        self.viewport_transition_stability_wake = None;
        self.schedule_viewport_transition_stability_wake(transition_started, cx);
        let viewport_height = window.viewport_size().height / px(1.);
        let pointer_y = window.mouse_position().y / px(1.);
        let top_hover_end = Self::fullscreen_top_hover_end();
        self.fullscreen_pointer_near_overlay = is_fullscreen
            && pointer_y >= 0.
            && pointer_y < viewport_height
            && (pointer_y <= top_hover_end || pointer_y >= viewport_height - 56.);
        self.fullscreen_overlay_until = self
            .fullscreen_pointer_near_overlay
            .then(|| Instant::now() + Duration::from_secs(1));
        if self.fullscreen_overlay_until.is_some() {
            self.schedule_fullscreen_overlay_expiry(cx);
        }
        if !is_fullscreen {
            self.fullscreen_pointer_near_overlay = false;
            self.fullscreen_overlay_until = None;
        }
    }

    fn request_fullscreen_state(
        &mut self,
        target: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let actual = window.is_fullscreen();
        self.fullscreen_target = Some(target);
        if !self.fullscreen_toggle_pending && actual != target {
            self.fullscreen_toggle_pending = true;
            window.toggle_fullscreen();
        } else if !self.fullscreen_toggle_pending && actual == target {
            self.fullscreen_target = None;
        }
        cx.notify();
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .fullscreen_target
            .unwrap_or_else(|| window.is_fullscreen());
        self.request_fullscreen_state(!target, window, cx);
    }

    fn reconcile_fullscreen_state(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let actual = window.is_fullscreen();
        let changed = actual != self.current_fullscreen;
        if changed {
            let previous = self.current_fullscreen;
            self.current_fullscreen = actual;
            self.fullscreen_toggle_pending = false;
            // The restore rect is present only for direct fullscreen startup.
            // Keep geometry restoration independent from opened_as_fullscreen,
            // which controls Library-specific Escape behavior.
            if previous && !actual && self.fullscreen_windowed_rect.is_some() {
                self.pending_fullscreen_windowed_rect = self.fullscreen_windowed_rect.take();
                self.fullscreen_windowed_rect_adjustment_attempts = 0;
            }
            self.begin_fullscreen_transition(previous, actual, window, cx);
        }
        let Some(target) = self.fullscreen_target else {
            return changed;
        };
        if self.fullscreen_toggle_pending {
            return changed;
        }
        if actual == target {
            self.fullscreen_target = None;
        } else {
            self.fullscreen_toggle_pending = true;
            window.toggle_fullscreen();
        }
        changed
    }

    fn on_window_geometry_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fullscreen_changed = self.reconcile_fullscreen_state(window, cx);
        let pointer_state_changed = self.refresh_fullscreen_pointer_state(window);
        let viewport_changed = self.update_document_viewport(window, cx);
        if (fullscreen_changed || pointer_state_changed) && !viewport_changed {
            // A fullscreen transition can change child visibility even if the rounded viewport
            // dimensions are equal (for example on a same-sized display). A bounds change can
            // also move the pointer into or out of the overlay region without a mouse event.
            cx.notify();
        } else if !fullscreen_changed && !pointer_state_changed && !viewport_changed {
            // Dialog height and cached-root allocation can change without changing the decode
            // viewport's integer dimensions.
            self.publish_presentation_inputs_from(window, cx);
        }
    }

    fn refresh_fullscreen_pointer_state(&mut self, window: &Window) -> bool {
        let previous = self.fullscreen_pointer_near_overlay;
        let viewport_height = window.viewport_size().height / px(1.);
        let pointer_y = window.mouse_position().y / px(1.);
        self.fullscreen_pointer_near_overlay = window.is_fullscreen()
            && pointer_y >= 0.
            && pointer_y < viewport_height
            && (pointer_y <= Self::fullscreen_top_hover_end()
                || pointer_y >= viewport_height - VIEWER_FULLSCREEN_BOTTOM_REGION);
        previous != self.fullscreen_pointer_near_overlay
    }

    fn viewport_transition_active(&self) -> bool {
        self.fullscreen_toggle_pending
            || self.fullscreen_target.is_some()
            || self
                .viewport_transition_started_at
                .is_some_and(|started| started.elapsed() < Duration::from_secs(2))
    }

    fn schedule_viewport_transition_stability_wake(
        &mut self,
        started: Instant,
        cx: &mut Context<Self>,
    ) {
        if self.viewport_transition_stability_wake == Some(started) {
            return;
        }
        self.viewport_transition_stability_wake = Some(started);
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.viewport_transition_started_at != Some(started)
                    || this.viewport_transition_stability_wake != Some(started)
                {
                    return;
                }
                this.viewport_transition_stability_wake = None;
                this.viewport_transition_started_at = None;
                if let Some(document) = this.document.as_mut() {
                    document.reconcile_viewport_change();
                }
                this.advance_visible_animations(cx);
                this.enqueue_document_visible_and_neighbors(cx);
                this.refresh_committed_display_images();
                this.schedule_gpu_warmup_reconcile(cx);
                this.resume_expired_slideshow_tick_after_viewport_transition(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn schedule_render_followup(&mut self, cx: &mut Context<Self>) {
        let (document_generation, current) = self
            .document
            .as_ref()
            .map(|document| (document.generation, document.current))
            .unwrap_or_default();
        let token = (
            self.document_session_id,
            self.open_generation,
            document_generation,
            current,
        );
        if self.render_followup_scheduled == Some(token) {
            return;
        }
        self.render_followup_scheduled = Some(token);
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.render_followup_scheduled != Some(token) {
                    return;
                }
                this.render_followup_scheduled = None;
                let current_target = this.document.as_ref().map(|document| {
                    (
                        this.document_session_id,
                        this.open_generation,
                        document.generation,
                        document.current,
                    )
                });
                if current_target == Some(token) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn observe_viewport_transition(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.viewport_transition_started_at = Some(now);
        self.viewport_transition_stability_wake = None;
        self.schedule_viewport_transition_stability_wake(now, cx);
    }

    fn update_document_viewport(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let fullscreen = window.is_fullscreen();
        let viewport = window.viewport_size();
        let width = ((viewport.width / px(1.)) - if fullscreen { 0. } else { 16. }).max(1.) as u32;
        let height = if fullscreen {
            (viewport.height / px(1.)).max(1.) as u32
        } else {
            ((viewport.height / px(1.))
                - crate::gpui_port::components::TOOLBAR_HEIGHT
                - VIEWER_WINDOW_PROGRESS_HEIGHT)
                .max(1.) as u32
        };
        let full_equivalent_viewport = window
            .display(cx)
            .map(|display| {
                let size = display.bounds().size;
                (
                    (size.width / px(1.)).max(1.) as u32,
                    (size.height / px(1.)).max(1.) as u32,
                )
            })
            .unwrap_or((width, height));
        self.target_viewport = (width, height);
        self.full_equivalent_viewport = full_equivalent_viewport;
        let changed = self.document.as_mut().is_some_and(|document| {
            let changed = document.set_viewport(
                width,
                height,
                full_equivalent_viewport.0,
                full_equivalent_viewport.1,
            );
            if document.initial_load_pending() {
                document.start_initial_load(&[]);
            }
            changed
        });
        if changed {
            self.l1_frames.gpu_upload_failure_attempts.clear();
            self.l1_frames.gpu_upload_terminal_errors.clear();
            if !self.l1_frames.gpu_warmup_upload_failures.is_empty() {
                self.gpu_warmup_failure_revision = self.gpu_warmup_failure_revision.wrapping_add(1);
            }
            self.l1_frames.gpu_warmup_upload_failures.clear();
            self.observe_viewport_transition(cx);
            cx.notify();
        }
        changed
    }

    fn invalidate_fullscreen_overlay_expiry(&mut self) {
        self.fullscreen_overlay_timer_generation =
            self.fullscreen_overlay_timer_generation.wrapping_add(1);
        self.fullscreen_overlay_timer_scheduled = false;
        self.fullscreen_overlay_until = None;
    }

    fn schedule_fullscreen_overlay_expiry(&mut self, cx: &mut Context<Self>) {
        if !self.current_fullscreen || self.fullscreen_overlay_timer_scheduled {
            return;
        }
        let Some(until) = self.fullscreen_overlay_until else {
            return;
        };
        let generation = self.fullscreen_overlay_timer_generation;
        self.fullscreen_overlay_timer_scheduled = true;
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut wake_at = until;
            loop {
                let delay = wake_at.saturating_duration_since(Instant::now());
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                let next_wake_at = weak
                    .update(cx, |this, cx| {
                        if this.fullscreen_overlay_timer_generation != generation
                            || !this.current_fullscreen
                        {
                            return None;
                        }
                        match this.fullscreen_overlay_until {
                            Some(deadline) if Instant::now() < deadline => Some(deadline),
                            Some(_) => {
                                this.fullscreen_overlay_until = None;
                                this.fullscreen_overlay_timer_scheduled = false;
                                if !this.fullscreen_pointer_near_overlay && !this.progress_dragging
                                {
                                    cx.notify();
                                }
                                None
                            }
                            None => {
                                this.fullscreen_overlay_timer_scheduled = false;
                                None
                            }
                        }
                    })
                    .ok()
                    .flatten();
                let Some(deadline) = next_wake_at else {
                    break;
                };
                wake_at = deadline;
            }
        })
        .detach();
    }

    fn schedule_pending_placeholder_wake(&self, until: Instant, cx: &mut Context<Self>) {
        let delay = until.saturating_duration_since(Instant::now());
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let _ = weak.update(cx, |this, cx| {
                if this.pending_placeholder_after == Some(until) {
                    this.update_pending_placeholder(Instant::now(), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn update_pending_placeholder(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        let state = self.document.as_ref().map(|document| {
            let visible_pages = document.visible_pages();
            (
                document.displayed_current != Some(document.current),
                document.current,
                document.displayed_current.is_some(),
                document.has_visible_animation(&visible_pages),
                document.current_view_has_error(),
            )
        });
        let Some((pending, target, has_display, animation_visible, current_error)) = state else {
            self.pending_placeholder_target = None;
            self.pending_placeholder_after = None;
            self.pending_placeholder_visible = false;
            return false;
        };
        if !pending {
            self.pending_placeholder_target = None;
            self.pending_placeholder_after = None;
            self.pending_placeholder_visible = false;
            return false;
        }
        if !has_display {
            self.pending_placeholder_target = Some(target);
            self.pending_placeholder_after = None;
            self.pending_placeholder_visible = false;
            return false;
        }
        if current_error || animation_visible {
            self.pending_placeholder_target = Some(target);
            self.pending_placeholder_after = None;
            self.pending_placeholder_visible = false;
            return false;
        }
        if self.pending_placeholder_target != Some(target)
            || self.pending_placeholder_after.is_none()
        {
            self.pending_placeholder_target = Some(target);
            let until = now + VIEWER_PENDING_PLACEHOLDER_DELAY;
            self.pending_placeholder_after = Some(until);
            if !self.pending_placeholder_visible {
                self.schedule_pending_placeholder_wake(until, cx);
            }
        }
        let delay_elapsed = self
            .pending_placeholder_after
            .is_some_and(|until| now >= until);
        let navigation_consecutive_count = self
            .document
            .as_ref()
            .map_or(0, ViewerDocument::navigation_consecutive_count);
        if !self.pending_placeholder_visible && (navigation_consecutive_count >= 2 || delay_elapsed)
        {
            self.pending_placeholder_visible = true;
        }
        self.pending_placeholder_visible
    }

    fn schedule_slideshow_tick(&self, deadline: Instant, cx: &mut Context<Self>) {
        let delay = deadline.saturating_duration_since(Instant::now());
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let _ = weak.update(cx, |this, cx| this.slideshow_tick(deadline, cx));
        })
        .detach();
    }

    fn slideshow_active(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(ViewerDocument::slideshow_active)
    }

    fn stop_slideshow(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.stop_slideshow();
        }
    }

    fn wait_for_slideshow_display(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.mark_slideshow_wait_display();
        }
    }

    fn slideshow_display_is_committed(&self) -> bool {
        if self.retained_book_display.is_some() {
            return false;
        }
        let (Some(document), Some(snapshot)) =
            (self.document.as_ref(), self.last_display_snapshot.as_ref())
        else {
            return false;
        };
        if document.current_view_has_error()
            || document.visible_commit_pending()
            || document.displayed_current != Some(document.current)
            || snapshot.displayed_page != document.current
            || !crate::util::path_eq::paths_equivalent_for_selection(
                &snapshot.source,
                &document.path,
            )
        {
            return false;
        }

        snapshot
            .pages
            .iter()
            .any(|page| page.page == document.current && page.image.is_some())
    }

    fn arm_slideshow_after_committed_display(&mut self, cx: &mut Context<Self>) {
        if !self.slideshow_display_is_committed() {
            return;
        }
        let deadline = self.document.as_mut().and_then(|document| {
            if document.slideshow_active() && document.slideshow_arm_on_display() {
                document.arm_slideshow_from_now(Instant::now());
                document.slideshow_next_at()
            } else {
                None
            }
        });
        if let Some(deadline) = deadline {
            self.schedule_slideshow_tick(deadline, cx);
        }
    }

    fn resume_expired_slideshow_tick_after_viewport_transition(&self, cx: &mut Context<Self>) {
        if self.close_after_reading_session.is_some()
            || self.delete_book_dialog_open
            || self.page_range_dialog_open
            || self.viewport_transition_active()
        {
            return;
        }
        let Some(document) = self.document.as_ref() else {
            return;
        };
        if !document.slideshow_active() || document.slideshow_arm_on_display() {
            return;
        }
        if let Some(deadline) = document
            .slideshow_next_at()
            .filter(|deadline| *deadline <= Instant::now())
        {
            self.schedule_slideshow_tick(deadline, cx);
        }
    }

    fn slideshow_tick(&mut self, deadline: Instant, cx: &mut Context<Self>) {
        if self.close_after_reading_session.is_some()
            || !self.slideshow_active()
            || self
                .document
                .as_ref()
                .and_then(ViewerDocument::slideshow_next_at)
                != Some(deadline)
        {
            return;
        }
        if self.delete_book_dialog_open
            || self.page_range_dialog_open
            || self.viewport_transition_active()
        {
            return;
        }
        self.wait_for_slideshow_display();
        let advance_to_another_page = self.navigate_document(true, Instant::now(), false, true, cx);
        if !advance_to_another_page {
            self.stop_slideshow();
        }
        cx.notify();
    }

    fn navigate_document(
        &mut self,
        forward: bool,
        now: Instant,
        boundary_preview_enabled: bool,
        retain_navigation_on_no_move: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.close_after_reading_session.is_some() {
            return false;
        }
        let (navigation_snapshot, base_page, was_pending) = match self.document.as_mut() {
            Some(document) => {
                let snapshot = document.register_navigation_input(now);
                (
                    snapshot,
                    document.navigation_base_page(),
                    document.has_pending_interactive_display(),
                )
            }
            None => return false,
        };
        let mut moved = false;
        if let Some(document) = self.document.as_mut() {
            let before = document.current;
            document.navigate_from(base_page, forward);
            moved = before != document.current;
            if moved {
                document.record_navigation_request(was_pending);
            }
        }
        if moved {
            let gpu_cache_hits = self
                .document
                .as_ref()
                .map(|document| self.gpu_cache_hits_for_display(document))
                .unwrap_or_default();
            self.enqueue_document_visible_and_neighbors_with_cache_hits(&gpu_cache_hits, cx);

            self.clear_boundary_preview();
        } else if boundary_preview_enabled {
            if let Some(document) = self.document.as_mut() {
                document.restore_navigation_input(navigation_snapshot);
            }
            let at_boundary = self.document.as_ref().is_some_and(|document| {
                if forward {
                    document.boundary_preview_can_trigger(BoundaryPreviewDirection::Next)
                } else {
                    document.boundary_preview_can_trigger(BoundaryPreviewDirection::Previous)
                }
            });
            if at_boundary {
                self.begin_boundary_preview(if forward { 1 } else { -1 }, cx);
            }
        } else if !retain_navigation_on_no_move && let Some(document) = self.document.as_mut() {
            document.restore_navigation_input(navigation_snapshot);
        }
        moved
    }

    fn navigate(&mut self, forward: bool, now: Instant, cx: &mut Context<Self>) -> bool {
        if self.close_after_reading_session.is_some() {
            return false;
        }
        let allow_book_navigation = self.has_library_capabilities();
        let boundary_preview_enabled = self.document.as_ref().is_some_and(|document| {
            document.boundary_preview_enabled(allow_book_navigation, self.current_fullscreen)
        });
        self.stop_slideshow();
        self.wheel_accum = 0.0;
        let moved = self.navigate_document(forward, now, boundary_preview_enabled, false, cx);
        if moved {
            cx.notify();
        }
        moved
    }

    fn navigate_to_edge(&mut self, last: bool, now: Instant, cx: &mut Context<Self>) {
        if self.close_after_reading_session.is_some() {
            return;
        }
        let (navigation_snapshot, was_pending) = match self.document.as_mut() {
            Some(document) => {
                let snapshot = document.register_navigation_input(now);
                (snapshot, document.has_pending_interactive_display())
            }
            None => return,
        };
        let moved = if let Some(document) = self.document.as_mut() {
            let before = document.current;
            if last {
                document.last();
            } else {
                document.first();
            }
            if before != document.current {
                document.record_navigation_request(was_pending);
                true
            } else {
                false
            }
        } else {
            false
        };
        if moved {
            let gpu_cache_hits = self
                .document
                .as_ref()
                .map(|document| self.gpu_cache_hits_for_display(document))
                .unwrap_or_default();
            self.enqueue_document_visible_and_neighbors_with_cache_hits(&gpu_cache_hits, cx);

            self.clear_boundary_preview();
            cx.notify();
        } else if let Some(document) = self.document.as_mut() {
            document.restore_navigation_input(navigation_snapshot);
        }
    }

    fn seek_to_progress(&mut self, visual_value: f32, cx: &mut Context<Self>) -> bool {
        if self.close_after_reading_session.is_some() || self.viewport_transition_active() {
            return false;
        }
        let Some((page, current_page, was_pending)) = self.document.as_ref().and_then(|doc| {
            if doc.page_count == 0 {
                return None;
            }
            let max = doc.page_count.saturating_sub(1);
            let visual_page = ((visual_value.clamp(0., 1000.) / 1000.) * max as f32).round() as u32;
            let page = if doc.direction == ReadingDirection::RightToLeft {
                max.saturating_sub(visual_page)
            } else {
                visual_page
            };
            Some((page, doc.current, doc.has_pending_interactive_display()))
        }) else {
            return false;
        };
        if page == current_page {
            cx.notify();
            return true;
        }
        self.stop_slideshow();
        if let Some(doc) = self.document.as_mut() {
            doc.seek(page);
            doc.record_navigation_request(was_pending);
        } else {
            return false;
        }
        let gpu_cache_hits = self
            .document
            .as_ref()
            .map(|document| self.gpu_cache_hits_for_display(document))
            .unwrap_or_default();
        self.enqueue_document_visible_and_neighbors_with_cache_hits(&gpu_cache_hits, cx);

        self.wait_for_slideshow_display();
        self.clear_boundary_preview();
        cx.notify();
        true
    }

    fn send_ipc(&mut self, request: ViewerToLibrary) -> bool {
        self.send_ipc_with_open_attempt(request, None)
    }

    fn send_book_navigation(
        &mut self,
        forward: bool,
        request_id: u64,
        open_attempt_id: u64,
    ) -> bool {
        let request = if forward {
            ViewerToLibrary::RequestNextBook { request_id }
        } else {
            ViewerToLibrary::RequestPrevBook { request_id }
        };
        self.send_ipc_with_open_attempt(request, Some(open_attempt_id))
    }

    fn send_ipc_with_open_attempt(
        &mut self,
        request: ViewerToLibrary,
        book_open_attempt_id: Option<u64>,
    ) -> bool {
        if let Some(sender) = &self.ipc_tx {
            let pending = match &request {
                ViewerToLibrary::RequestViewerState {
                    request_id,
                    current_path,
                } => Some((
                    *request_id,
                    PendingViewerRequest::ViewerState {
                        path: current_path.clone(),
                        generation: self.open_generation,
                    },
                )),
                ViewerToLibrary::FavoriteToggle {
                    request_id,
                    current_path,
                } => Some((
                    *request_id,
                    PendingViewerRequest::Favorite {
                        path: current_path.clone(),
                        generation: self.open_generation,
                        previous: self.favorite_state,
                    },
                )),
                ViewerToLibrary::ApplyFilterToken { request_id, .. } => {
                    Some((*request_id, PendingViewerRequest::ApplyFilter))
                }
                ViewerToLibrary::ClearFilter { request_id } => {
                    Some((*request_id, PendingViewerRequest::ClearFilter))
                }
                ViewerToLibrary::RequestFilterState { request_id } => {
                    Some((*request_id, PendingViewerRequest::FilterState))
                }
                ViewerToLibrary::RequestAdjacentBooks { request_id, kind } => Some((
                    *request_id,
                    PendingViewerRequest::Adjacent {
                        kind: *kind,
                        source: self.source.clone(),
                        generation: self.open_generation,
                    },
                )),
                ViewerToLibrary::RequestNextBook { request_id }
                | ViewerToLibrary::RequestPrevBook { request_id } => {
                    let Some(open_attempt_id) = book_open_attempt_id else {
                        return false;
                    };
                    Some((
                        *request_id,
                        PendingViewerRequest::Navigation {
                            source: self.source.clone(),
                            source_generation: self.open_generation,
                            navigation_generation: self.navigation_generation,
                            forward: matches!(&request, ViewerToLibrary::RequestNextBook { .. }),
                            open_attempt_id,
                        },
                    ))
                }
                ViewerToLibrary::Delete { request_id, .. } => Some((
                    *request_id,
                    PendingViewerRequest::DeleteBook {
                        source: self.source.clone(),
                        generation: self.open_generation,
                        next_book: false,
                    },
                )),
                ViewerToLibrary::DeleteAndNext { request_id, .. } => Some((
                    *request_id,
                    PendingViewerRequest::DeleteBook {
                        source: self.source.clone(),
                        generation: self.open_generation,
                        next_book: true,
                    },
                )),
                ViewerToLibrary::RebuildSelectedImagesAsCbzAndNext { request_id, .. } => Some((
                    *request_id,
                    PendingViewerRequest::RebuildPages {
                        source: self.source.clone(),
                        generation: self.open_generation,
                    },
                )),
                ViewerToLibrary::ReadingSessionFinished { request_id, .. } => Some((
                    *request_id,
                    PendingViewerRequest::ReadingSession {
                        generation: self.open_generation,
                    },
                )),
                ViewerToLibrary::BookNavigationLanded { .. } => None,
                ViewerToLibrary::SourceChanged { .. }
                | ViewerToLibrary::CoverChanged { .. }
                | ViewerToLibrary::Closed => None,
            };
            if let Some((request_id, kind)) = pending.as_ref() {
                if matches!(kind, PendingViewerRequest::Navigation { .. }) {
                    self.latest_navigation_request = Some(*request_id);
                }
                self.pending_requests.insert(*request_id, kind.clone());
            }
            let sent = sender.send(request).is_ok();
            if !sent {
                if let Some((request_id, _)) = pending.as_ref() {
                    self.pending_requests.remove(request_id);
                    if self.latest_navigation_request == Some(*request_id) {
                        self.latest_navigation_request = None;
                    }
                }
                self.ipc_connected = false;
                self.ipc_tx = None;
            }
            sent
        } else {
            false
        }
    }

    fn schedule_page_range_response_timeout(&self, request_id: u64, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this
                    .pending_requests
                    .get(&request_id)
                    .is_some_and(|request| {
                        matches!(request, PendingViewerRequest::RebuildPages { .. })
                    })
                {
                    this.pending_requests.remove(&request_id);
                    this.page_range_rebuild_in_flight = false;
                    this.page_range_delete_error = Some(
                        "No response from Library; the archive will be revalidated before a retry"
                            .into(),
                    );
                    this.show_error_feedback("Page rebuild response timed out", cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn schedule_delete_dialog_probe_timeout(&self, request_id: u64, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this
                    .pending_requests
                    .get(&request_id)
                    .is_some_and(|request| {
                        matches!(request, PendingViewerRequest::DeleteDialogProbe { .. })
                    })
                {
                    this.pending_requests.remove(&request_id);
                    this.delete_book_dialog_pending = false;
                    this.show_error_feedback(
                        "Library did not respond; deletion was not started",
                        cx,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn cancel_requests_for_generation(&mut self, generation: u64) {
        let retained_favorite_path = self
            .retained_book_display
            .as_ref()
            .map(|snapshot| snapshot.source.clone());
        let canceled = self
            .pending_requests
            .iter()
            .filter_map(|(request_id, request)| {
                let request_generation = match request {
                    PendingViewerRequest::Favorite { path, .. }
                        if retained_favorite_path
                            .as_ref()
                            .is_some_and(|retained_path| {
                                crate::util::path_eq::paths_equivalent_for_selection(
                                    path,
                                    retained_path,
                                )
                            }) =>
                    {
                        None
                    }
                    PendingViewerRequest::ViewerState { generation, .. }
                    | PendingViewerRequest::Favorite { generation, .. }
                    | PendingViewerRequest::Adjacent { generation, .. }
                    | PendingViewerRequest::DeleteDialogProbe { generation, .. }
                    | PendingViewerRequest::DeleteBook { generation, .. }
                    | PendingViewerRequest::RebuildPages { generation, .. }
                    | PendingViewerRequest::ReadingSession { generation } => Some(*generation),
                    PendingViewerRequest::Navigation { .. }
                    | PendingViewerRequest::FilterState
                    | PendingViewerRequest::ApplyFilter
                    | PendingViewerRequest::ClearFilter => None,
                };
                (request_generation == Some(generation)).then_some(*request_id)
            })
            .collect::<Vec<_>>();
        let mut canceled = canceled;
        canceled.sort_unstable();
        for request_id in canceled {
            let request = self.pending_requests.remove(&request_id);
            if let Some(PendingViewerRequest::Favorite { path, previous, .. }) = request.as_ref() {
                self.settle_favorite_display_snapshot(path, *previous);
            }
            if matches!(
                request,
                Some(PendingViewerRequest::DeleteDialogProbe { .. })
            ) {
                self.delete_book_dialog_pending = false;
            }
            if self.latest_navigation_request == Some(request_id) {
                self.latest_navigation_request = None;
            }
            if self.close_after_reading_session == Some(request_id) {
                self.close_after_reading_session = None;
            }
        }
    }

    fn advance_open_generation_preserving_favorite(&mut self) {
        let previous_generation = self.open_generation;
        let next_generation = previous_generation.wrapping_add(1);
        for request in self.pending_requests.values_mut() {
            if let PendingViewerRequest::Favorite { generation, .. } = request
                && *generation == previous_generation
            {
                *generation = next_generation;
            }
        }
        self.cancel_requests_for_generation(previous_generation);
        self.open_generation = next_generation;
    }

    fn next_request_id(&mut self) -> u64 {
        self.ipc_request_id = self.ipc_request_id.saturating_add(1);
        self.ipc_request_id
    }

    fn reserve_open_attempt_id(&mut self) -> u64 {
        self.next_open_attempt_id = self.next_open_attempt_id.wrapping_add(1).max(1);
        self.next_open_attempt_id
    }

    fn notify_reading_session(&mut self) -> Option<u64> {
        if let Some(request_id) = self
            .pending_requests
            .iter()
            .find_map(|(request_id, request)| {
                matches!(request, PendingViewerRequest::ReadingSession { generation }
                if *generation == self.open_generation)
                .then_some(*request_id)
            })
        {
            return Some(request_id);
        }
        let (book_path, snapshot) = self.document.as_mut().and_then(|doc| {
            doc.take_reading_session_snapshot()
                .map(|snapshot| (doc.path.clone(), snapshot))
        })?;
        let request_id = self.next_request_id();
        let request = ViewerToLibrary::ReadingSessionFinished {
            request_id,
            book_path,
            displayed_any_page: snapshot.displayed_any_page,
            reached_end: snapshot.reached_end,
            resume_page: snapshot.resume_page,
            page_count: snapshot.page_count,
        };
        let sent = self.send_ipc(request);
        let pending = self.pending_requests.contains_key(&request_id);
        if !sent || !pending {
            if let Some(document) = self.document.as_mut() {
                document.complete_reading_session_notification();
            }
            return None;
        }
        Some(request_id)
    }

    fn discard_reading_session_notification(&mut self) {
        if let Some(document) = self.document.as_mut() {
            document.discard_reading_session_notification();
        }
    }

    fn adjacent_book(&mut self, step: isize, cx: &mut Context<Self>) {
        if !self.has_library_capabilities() {
            self.show_error_feedback("Library connection unavailable", cx);
            return;
        }
        if step == 0 {
            return;
        }
        self.stop_slideshow();
        let request_id = self.next_request_id();
        let forward = step > 0;
        let open_attempt_id = self.reserve_open_attempt_id();
        if !self.send_book_navigation(forward, request_id, open_attempt_id) {
            self.clear_book_navigation();
            self.show_error_feedback("Library connection unavailable", cx);
            cx.notify();
        }
    }

    fn listen_ipc(&mut self, rx: mpsc::Receiver<LibraryToViewer>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            loop {
                let (returned, event) = cx
                    .background_spawn(async move {
                        let event = receiver.recv();
                        (receiver, event)
                    })
                    .await;
                receiver = returned;
                let Ok(event) = event else {
                    let _ = weak.update(cx, |this, cx| {
                        let close_window = this.close_after_reading_session.take().is_some();
                        let page_range_failed = this.pending_requests.values().any(|request| {
                            matches!(request, PendingViewerRequest::RebuildPages { .. })
                        });
                        let favorite_failed = this.cancel_favorite_requests_on_disconnect();
                        this.ipc_tx = None;
                        this.ipc_connected = false;
                        this.delete_book_dialog_pending = false;
                        this.clear_book_navigation();
                        this.pending_requests.clear();
                        this.clear_boundary_preview();
                        if page_range_failed {
                            this.page_range_rebuild_in_flight = false;
                            this.page_range_retry_budget = 0;
                            this.page_range_delete_error = Some(
                                tr(this.app_settings.ui_language, TextKey::DeleteRangeFailed)
                                    .to_owned(),
                            );
                        }
                        if favorite_failed {
                            this.show_error_feedback(
                                tr(this.app_settings.ui_language, TextKey::FavoriteUpdateFailed),
                                cx,
                            );
                        }
                        if close_window {
                            let handle = this.window_handle;
                            let _ = cx.update_window(handle, |_, window, app| {
                                crate::platform::close_window(window, app)
                            });
                        }
                        cx.notify();
                    });
                    break;
                };
                if weak
                    .update(cx, |this, cx| this.handle_ipc_reply(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn listen_ipc_connection(&mut self, rx: mpsc::Receiver<bool>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            loop {
                let (returned, event) = cx
                    .background_spawn(async move {
                        let event = receiver.recv();
                        (receiver, event)
                    })
                    .await;
                receiver = returned;
                let Ok(connected) = event else {
                    let _ = weak.update(cx, |this, cx| {
                        this.ipc_connected = false;
                        this.ipc_tx = None;
                        this.clear_book_navigation();
                        this.cancel_favorite_requests_on_disconnect();
                        this.delete_book_dialog_pending = false;
                        this.pending_requests.retain(|_, request| {
                            !matches!(request, PendingViewerRequest::DeleteDialogProbe { .. })
                        });
                        cx.notify();
                    });
                    break;
                };
                let result = weak.update(cx, |this, cx| {
                    let was_connected = this.ipc_connected;
                    let connected_now = library_connection_needs_resync(was_connected, connected);
                    this.ipc_connected = connected;
                    if !connected {
                        this.ipc_tx = None;
                        this.clear_book_navigation();
                        let had_favorite_requests = this.cancel_favorite_requests_on_disconnect();
                        this.delete_book_dialog_pending = false;
                        let stale_request_ids = this
                            .pending_requests
                            .iter()
                            .filter_map(|(request_id, request)| {
                                matches!(
                                    request,
                                    PendingViewerRequest::Adjacent { .. }
                                        | PendingViewerRequest::ViewerState { .. }
                                        | PendingViewerRequest::FilterState
                                        | PendingViewerRequest::DeleteDialogProbe { .. }
                                )
                                .then_some(*request_id)
                            })
                            .collect::<Vec<_>>();
                        for request_id in stale_request_ids {
                            this.pending_requests.remove(&request_id);
                        }
                        this.adjacent_prev_path = None;
                        this.adjacent_next_path = None;
                        this.clear_boundary_preview();
                        if had_favorite_requests {
                            this.show_error_feedback(
                                tr(this.app_settings.ui_language, TextKey::FavoriteUpdateFailed),
                                cx,
                            );
                        }
                    } else if connected_now {
                        let request_id = this.next_request_id();
                        this.send_ipc(ViewerToLibrary::RequestViewerState {
                            request_id,
                            current_path: this.source.clone(),
                        });
                        this.preload_adjacent_books();
                    }
                    cx.notify();
                });
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn toggle_slideshow(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_active() {
            self.stop_slideshow();
        } else if !self.slideshow_start_blocked()
            && self.document.as_ref().is_some_and(|doc| doc.page_count > 0)
        {
            self.clear_boundary_preview();
            let display_failed = self
                .document
                .as_ref()
                .is_some_and(ViewerDocument::current_view_has_error);
            if display_failed {
                self.stop_slideshow();
            } else {
                let display_ready = self.slideshow_display_is_committed();
                let deadline = self.document.as_mut().and_then(|document| {
                    document.start_slideshow(Instant::now(), display_ready);
                    document.slideshow_next_at()
                });
                if let Some(deadline) = deadline {
                    self.schedule_slideshow_tick(deadline, cx);
                }
            }
        }
        cx.notify();
    }

    fn slideshow_start_blocked(&self) -> bool {
        self.close_after_reading_session.is_some()
            || self.retained_book_display.is_some()
            || self.delete_book_dialog_pending
            || self.delete_book_dialog_open
            || self.page_range_dialog_open
            || self.page_range_rebuild_in_flight
            || self.delete_start.is_some()
            || self.delete_end.is_some()
            || self.active_filter_context_menu.is_some()
            || self.active_viewer_dropdown_menu.is_some()
    }

    fn set_viewer_dropdown_menu_open(&mut self, menu: &'static str, open: bool) {
        if open {
            self.active_viewer_dropdown_menu = Some(menu);
        } else if self.active_viewer_dropdown_menu == Some(menu) {
            self.active_viewer_dropdown_menu = None;
        }
    }

    fn clear_delete_range(&mut self, cx: &mut Context<Self>) {
        self.stop_slideshow();
        self.delete_start = None;
        self.delete_end = None;
        self.page_range_dialog_open = false;
        self.page_range_delete_choice = PageRangeDeleteChoice::Confirm;
        self.page_range_rebuild_in_flight = false;
        self.page_range_retry_budget = 0;
        self.page_range_delete_error = None;
        self.pending_page_delete = None;
        cx.notify();
    }

    fn clear_delete_range_selection(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_active() {
            return;
        }
        self.stop_slideshow();
        self.delete_start = None;
        self.delete_end = None;
        cx.notify();
    }

    fn close_page_range_delete_dialog(&mut self, cx: &mut Context<Self>) {
        self.page_range_dialog_open = false;
        self.page_range_delete_choice = PageRangeDeleteChoice::Confirm;
        self.page_range_rebuild_in_flight = false;
        self.page_range_retry_budget = 0;
        self.page_range_delete_error = None;
        self.pending_page_delete = None;
        cx.notify();
    }

    fn listen_external_results(&mut self, rx: mpsc::Receiver<()>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut receiver = rx;
            loop {
                let (r, signal) = cx
                    .background_spawn(async move {
                        let signal = receiver.recv();
                        (receiver, signal)
                    })
                    .await;
                receiver = r;
                if signal.is_err() {
                    break;
                }
                if weak
                    .update(cx, |this, cx| {
                        while let Some(result) = this.external_worker.try_recv() {
                            this.handle_external_tool_result(result, cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn run_viewer_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.slideshow_active() || self.retained_book_display.is_some() {
            return;
        }
        let Some(tool) = self.app_settings.external_tools.get(index).cloned() else {
            return;
        };
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        let path = doc.path.clone();
        if self
            .external_active
            .as_ref()
            .is_some_and(|active| active.tool_index == index && active.target_path == path)
            || self
                .external_queue
                .iter()
                .any(|queued| queued.tool_index == index && queued.target_path == path)
        {
            return;
        }
        let request_id = self.external_request_id;
        self.external_request_id = self.external_request_id.saturating_add(1);
        let req = ExternalToolRunRequest {
            request_id,
            tool_index: index,
            tool_name: tool.name.clone(),
            executable: crate::domain::app_settings::normalize_external_tool_executable(
                &tool.executable,
            ),
            args: tool.args,
            background: tool.background,
            target_path: path.clone(),
            target_paths: vec![path],
            accepted_at: Instant::now(),
        };
        if self.external_active.is_some() {
            self.external_queue.push_back(req);
        } else {
            self.start_viewer_external_tool(req);
        }
        cx.notify();
    }

    fn start_viewer_external_tool(&mut self, request: ExternalToolRunRequest) {
        if self.external_worker.request(request.clone()) {
            self.external_active = Some(request);
            self.external_feedback = None;
        }
    }

    fn handle_external_tool_result(
        &mut self,
        result: crate::infra::worker::external_tool_worker::ExternalToolRunResult,
        cx: &mut Context<Self>,
    ) {
        let matches_active = self.external_active.as_ref().is_some_and(|active| {
            active.request_id == result.request_id
                && active.tool_index == result.tool_index
                && active.target_path == result.target_path
        });
        if !matches_active {
            return;
        }
        self.external_active = None;
        if result.success && result.background && self.has_library_capabilities() {
            self.send_ipc(ViewerToLibrary::SourceChanged {
                path: result.target_path.clone(),
            });
        }
        let success_until = result
            .success
            .then(|| Instant::now() + Duration::from_secs(3));
        self.external_feedback = Some(ExternalToolFeedback {
            tool_index: result.tool_index,
            path: result.target_path.clone(),
            succeeded: result.success,
            success_until,
        });
        if let Some(until) = success_until {
            self.schedule_external_tool_success_expiry(
                result.tool_index,
                result.target_path.clone(),
                until,
                cx,
            );
        }
        if !result.success {
            self.show_error_feedback(
                format!(
                    "{}: {}",
                    result.tool_name,
                    result.message.as_deref().unwrap_or("failed")
                ),
                cx,
            );
        }
        while let Some(request) = self.external_queue.pop_front() {
            self.start_viewer_external_tool(request);
            if self.external_active.is_some() {
                break;
            }
        }
    }

    fn schedule_external_tool_success_expiry(
        &self,
        tool_index: usize,
        path: PathBuf,
        until: Instant,
        cx: &mut Context<Self>,
    ) {
        let delay = until.saturating_duration_since(Instant::now());
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let _ = weak.update(cx, |this, cx| {
                let should_clear = this.external_feedback.as_ref().is_some_and(|feedback| {
                    feedback.tool_index == tool_index
                        && feedback.path == path
                        && feedback.success_until == Some(until)
                });
                if should_clear {
                    this.external_feedback = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn launch_web_search(&mut self, index: usize, token: &str) {
        web_search::launch(&self.app_settings, index, token);
    }

    fn search_book(&mut self, index: usize, token: &str) {
        self.launch_web_search(index, token);
    }

    fn request_filter_state(&mut self, cx: &mut Context<Self>) {
        if !self.can_use_library_filter() {
            return;
        }
        let previous_requests = self
            .pending_requests
            .iter()
            .filter_map(|(request_id, request)| {
                matches!(request, PendingViewerRequest::FilterState).then_some(*request_id)
            })
            .collect::<Vec<_>>();
        for request_id in previous_requests {
            self.pending_requests.remove(&request_id);
        }
        self.filter_active = None;
        self.refresh_filter_context_menu(cx);
        let request_id = self.next_request_id();
        self.send_ipc(ViewerToLibrary::RequestFilterState { request_id });
        cx.notify();
    }

    fn context_menu_args(
        &self,
        clicked_page: Option<u32>,
        view: WeakEntity<Self>,
    ) -> ViewerContextMenuArgs {
        let filename = self
            .source
            .file_name()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                self.source
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let tokens = parse_filename_tokens(&filename);
        let searches = if tokens.is_empty() {
            Vec::new()
        } else {
            web_search::menu_items(&self.app_settings.web_searches)
        };
        let language = self.app_settings.ui_language;
        let can_filter = self.can_use_library_filter();
        ViewerContextMenuArgs {
            tokens,
            extension: viewer_filename_extension(&filename),
            path: self.source.clone(),
            searches,
            can_filter,
            show_clear_filter: can_filter && self.filter_active == Some(true),
            language,
            view,
            page_actions: ViewerPageActions {
                page: clicked_page.unwrap_or_else(|| {
                    self.document
                        .as_ref()
                        .map(ViewerDocument::visible_current)
                        .unwrap_or(0)
                }),
                can_cover: self.can_set_cover(),
                has_spread: self
                    .document
                    .as_ref()
                    .is_some_and(|document| document.visible_pages().len() > 1),
                can_delete_page_range: self.can_delete_page_range(),
                range_start: self
                    .retained_book_display
                    .is_none()
                    .then_some(self.delete_start)
                    .flatten(),
                range_end: self
                    .retained_book_display
                    .is_none()
                    .then_some(self.delete_end)
                    .flatten(),
                language,
            },
        }
    }

    fn refresh_filter_context_menu(&mut self, cx: &mut Context<Self>) {
        let Some((menu, mut args)) = self.active_filter_context_menu.clone() else {
            return;
        };
        args.show_clear_filter = args.can_filter && self.filter_active == Some(true);
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            let _ = menu.update_in(cx, move |menu, window, cx| {
                menu.rebuild(window, cx, move |menu, window, cx| {
                    add_viewer_context_menu(menu, args, window, cx)
                });
            });
        })
        .detach();
    }

    fn filter_by_token(&mut self, token: &str, cx: &mut Context<Self>) {
        if !self.can_use_library_filter() {
            return;
        }
        let request_id = self.next_request_id();
        let sent = self.send_ipc(ViewerToLibrary::ApplyFilterToken {
            request_id,
            token: token.to_owned(),
        });
        if sent {
            self.filter_active = None;
            self.refresh_filter_context_menu(cx);
        } else {
            self.show_error_feedback("Library connection unavailable", cx);
        }
        cx.notify();
    }

    fn clear_library_filter(&mut self, cx: &mut Context<Self>) {
        if !self.can_use_library_filter() {
            return;
        }
        let request_id = self.next_request_id();
        if !self.send_ipc(ViewerToLibrary::ClearFilter { request_id }) {
            self.show_error_feedback("Library connection unavailable", cx);
        } else {
            cx.notify();
        }
    }

    fn toggle_book_favorite(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_active()
            || self.retained_book_display.is_some()
            || !self.has_library_capabilities()
        {
            return;
        }
        let Some(path) = self.document.as_ref().map(|document| document.path.clone()) else {
            return;
        };
        // The button is also disabled while pending, but keep the single-flight rule here so
        // duplicate actions cannot create competing replies for the same book path.
        if self.favorite_state_for_path(&path).1 {
            return;
        }
        let request_id = self.next_request_id();
        if self.send_ipc(ViewerToLibrary::FavoriteToggle {
            request_id,
            current_path: path.clone(),
        }) {
            self.favorite_state = ViewerFavoriteState::Unknown;
            self.refresh_favorite_display_snapshots(&path);
        } else {
            self.show_error_feedback(
                tr(self.app_settings.ui_language, TextKey::FavoriteUpdateFailed),
                cx,
            );
        }
        cx.notify();
    }

    fn set_cover_from_page(&mut self, cx: &mut Context<Self>) {
        if !self.can_set_cover() {
            return;
        }
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        let book = doc.path.clone();
        let page = doc.visible_current();
        self.set_cover_setting(book, CoverSetting::Page(page), cx);
    }

    fn set_cover_from_page_at(&mut self, page: u32, cx: &mut Context<Self>) {
        if !self.can_set_cover() {
            return;
        }
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        if page >= doc.page_count {
            return;
        }
        self.set_cover_setting(doc.path.clone(), CoverSetting::Page(page), cx);
    }

    fn set_cover_from_spread(&mut self, cx: &mut Context<Self>) {
        if !self.can_set_cover() {
            return;
        }
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        let pages = doc.visible_pages();
        if pages.len() < 2 {
            return;
        }
        let (left, right) = (pages[0], pages[1]);
        let path = doc.path.clone();
        self.set_cover_setting(path, CoverSetting::Spread { left, right }, cx);
    }

    fn reset_cover_setting(&mut self, cx: &mut Context<Self>) {
        if !self.can_set_cover() {
            return;
        }
        let Some(path) = self.document.as_ref().map(|doc| doc.path.clone()) else {
            return;
        };
        self.set_cover_setting(path, CoverSetting::Default, cx);
    }

    fn set_cover_setting(&mut self, book: PathBuf, setting: CoverSetting, cx: &mut Context<Self>) {
        self.settings.set_cover_setting(book.clone(), setting);
        let sent = self.send_ipc(ViewerToLibrary::CoverChanged { current_path: book });
        if !sent {
            self.show_error_feedback("Library refresh could not be sent", cx);
        }
    }

    fn delete_book(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_active() || self.retained_book_display.is_some() {
            return;
        }
        self.stop_slideshow();
        if self.delete_book_dialog_pending || self.delete_book_dialog_open {
            return;
        }
        if !self.has_library_capabilities() {
            self.show_error_feedback("Deleting a book requires a connected Library", cx);
            return;
        }
        if self.document.is_none() {
            return;
        }
        let request_id = self.next_request_id();
        let sent = self.send_ipc(ViewerToLibrary::RequestAdjacentBooks {
            request_id,
            kind: AdjacentBooksKind::DeleteDialog,
        });
        if !sent {
            self.show_error_feedback("Deleting a book requires a connected Library", cx);
            return;
        }
        self.pending_requests.insert(
            request_id,
            PendingViewerRequest::DeleteDialogProbe {
                source: self.source.clone(),
                generation: self.open_generation,
            },
        );
        self.delete_book_dialog_pending = true;
        self.schedule_delete_dialog_probe_timeout(request_id, cx);
        cx.notify();
    }

    fn confirm_delete_book(&mut self, next_book: bool, cx: &mut Context<Self>) {
        if self.slideshow_active() || self.retained_book_display.is_some() {
            return;
        }
        self.delete_book_dialog_open = false;
        if !self.has_library_capabilities() {
            self.show_error_feedback("Deleting a book requires a connected Library", cx);
            return;
        }
        let Some(current) = self.document.as_ref().map(|doc| doc.path.clone()) else {
            return;
        };
        // Release file handles before the Library starts the confirmed delete.
        self.advance_open_generation_preserving_favorite();
        let request_id = self.next_request_id();
        let book_id = BookId::from_path(&current);
        if !self.send_ipc(if next_book {
            ViewerToLibrary::DeleteAndNext {
                request_id,
                book_id,
            }
        } else {
            ViewerToLibrary::Delete {
                request_id,
                book_id,
            }
        }) {
            self.show_error_feedback(tr(self.app_settings.ui_language, TextKey::DeleteFailed), cx);
        }
    }

    fn move_delete_choice(&mut self, right: bool) {
        if self.slideshow_active() {
            return;
        }
        self.delete_book_choice = match (self.delete_book_choice, right) {
            (ViewerDeleteChoice::DeleteAndClose, false) => ViewerDeleteChoice::DeleteAndClose,
            (ViewerDeleteChoice::DeleteAndClose, true) => ViewerDeleteChoice::DeleteAndNext,
            (ViewerDeleteChoice::DeleteAndNext, false) => ViewerDeleteChoice::DeleteAndClose,
            (ViewerDeleteChoice::DeleteAndNext, true) => ViewerDeleteChoice::Cancel,
            (ViewerDeleteChoice::Cancel, false) => ViewerDeleteChoice::DeleteAndNext,
            (ViewerDeleteChoice::Cancel, true) => ViewerDeleteChoice::Cancel,
        };
    }

    fn activate_delete_book_choice(
        &mut self,
        choice: ViewerDeleteChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slideshow_active() || !self.delete_book_dialog_open || self.page_range_dialog_open {
            return;
        }
        match choice {
            ViewerDeleteChoice::DeleteAndClose => self.confirm_delete_book(false, cx),
            ViewerDeleteChoice::DeleteAndNext => self.confirm_delete_book(true, cx),
            ViewerDeleteChoice::Cancel => {
                self.delete_book_dialog_open = false;
                self.delete_book_choice = ViewerDeleteChoice::DeleteAndNext;
                cx.notify();
            }
        }
        if !self.delete_book_dialog_open {
            window.focus(&self.focus, cx);
        }
    }

    fn page_range_confirm_enabled(&self) -> bool {
        !self.page_range_rebuild_in_flight
            && (self.page_range_delete_error.is_none() || self.page_range_retry_budget > 0)
    }

    fn activate_page_range_choice(
        &mut self,
        choice: PageRangeDeleteChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slideshow_active()
            || !self.page_range_dialog_open
            || self.page_range_rebuild_in_flight
        {
            return;
        }
        match choice {
            PageRangeDeleteChoice::Confirm if self.page_range_confirm_enabled() => {
                self.page_range_delete_choice = PageRangeDeleteChoice::Confirm;
                self.confirm_page_range_delete(cx);
            }
            PageRangeDeleteChoice::Confirm => {}
            PageRangeDeleteChoice::Cancel => {
                self.close_page_range_delete_dialog(cx);
                let focus = if self.delete_book_dialog_open {
                    let handles = self.dialogs.read(cx).focus_handles();
                    match self.delete_book_choice {
                        ViewerDeleteChoice::DeleteAndClose => handles.delete_and_close,
                        ViewerDeleteChoice::DeleteAndNext => handles.delete_and_next,
                        ViewerDeleteChoice::Cancel => handles.delete_cancel,
                    }
                } else {
                    self.focus.clone()
                };
                window.focus(&focus, cx);
            }
        }
    }

    fn mark_delete_start(&mut self, cx: &mut Context<Self>) {
        if let Some(doc) = self.document.as_ref() {
            let page = doc
                .visible_pages()
                .into_iter()
                .min()
                .unwrap_or(doc.visible_current());
            self.mark_delete_start_at(page, cx);
        }
    }

    fn mark_delete_start_at(&mut self, page: u32, cx: &mut Context<Self>) {
        if self.slideshow_active() || !self.can_delete_page_range() {
            return;
        }
        self.stop_slideshow();
        if self
            .document
            .as_ref()
            .is_some_and(|doc| page < doc.page_count)
        {
            self.delete_start = Some(page);
            cx.notify();
        }
    }

    fn mark_delete_end(&mut self, cx: &mut Context<Self>) {
        if let Some(doc) = self.document.as_ref() {
            let page = doc
                .visible_pages()
                .into_iter()
                .max()
                .unwrap_or(doc.visible_current());
            self.mark_delete_end_at(page, cx);
        }
    }

    fn mark_delete_end_at(&mut self, page: u32, cx: &mut Context<Self>) {
        if self.slideshow_active() || !self.can_delete_page_range() {
            return;
        }
        self.stop_slideshow();
        if self
            .document
            .as_ref()
            .is_some_and(|doc| page < doc.page_count)
        {
            self.delete_end = Some(page);
            cx.notify();
        }
    }

    fn delete_selected_pages(&mut self, cx: &mut Context<Self>, stop_slideshow: bool) {
        if self.slideshow_active() {
            return;
        }
        if stop_slideshow {
            self.stop_slideshow();
        }
        if !self.can_delete_page_range() {
            let message = if self.has_library_capabilities() {
                "Page deletion supports CBZ/ZIP/RAR/CBR only"
            } else {
                "Page deletion requires a connected Library"
            };
            self.show_error_feedback(message, cx);
            return;
        }
        let (Some(start), Some(end), Some(doc)) =
            (self.delete_start, self.delete_end, self.document.as_ref())
        else {
            self.show_error_feedback("Mark the beginning and end of the page range first", cx);
            return;
        };
        let low = start.min(end);
        let high = start.max(end);
        let path = doc.path.clone();
        let book_id = BookId::from_path(&path);
        let selected_count = (high - low + 1) as usize;
        let page_entries = &doc.page_entry_names;
        let total_pages = if page_entries.is_empty() {
            doc.page_count as usize
        } else {
            page_entries.len()
        };
        let all_pages_error = total_pages > 0 && selected_count >= total_pages;
        let delete_entries = (!all_pages_error
            && page_entries.len() == doc.page_count as usize
            && high < doc.page_count
            && (high as usize) < page_entries.len())
        .then(|| page_entries[low as usize..=high as usize].to_vec());
        self.pending_page_delete = Some((path, book_id, delete_entries));
        self.page_range_delete_choice = PageRangeDeleteChoice::Confirm;
        self.page_range_rebuild_in_flight = false;
        self.page_range_retry_budget = 0;
        self.page_range_delete_error = all_pages_error.then(|| {
            tr(
                self.app_settings.ui_language,
                TextKey::DeleteRangeAllPagesNotAllowed,
            )
            .to_owned()
        });
        self.page_range_dialog_open = true;
        cx.notify();
    }

    fn confirm_page_range_delete(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_active() || self.page_range_rebuild_in_flight {
            return;
        }
        if self.page_range_delete_error.is_some() {
            let _ = self.retry_page_range_delete(cx);
            cx.notify();
            return;
        }
        let Some((_, book_id, Some(delete_entries))) = self.pending_page_delete.clone() else {
            self.page_range_delete_error = Some(
                "Archive identity is unavailable; reopen the Viewer before deleting pages"
                    .to_owned(),
            );
            cx.notify();
            return;
        };
        self.stop_slideshow();
        // The Library owns the original rebuild transaction and metadata sync.
        self.advance_open_generation_preserving_favorite();
        self.page_range_rebuild_in_flight = true;
        self.page_range_retry_budget = 1;
        self.page_range_delete_error = None;
        let request_id = self.next_request_id();
        self.send_ipc(ViewerToLibrary::RebuildSelectedImagesAsCbzAndNext {
            request_id,
            book_id,
            delete_entries,
        });
        if !self.pending_requests.contains_key(&request_id) {
            self.page_range_rebuild_in_flight = false;
            self.page_range_retry_budget = 0;
            self.page_range_delete_error =
                Some(tr(self.app_settings.ui_language, TextKey::DeleteRangeFailed).to_owned());
        } else {
            self.schedule_page_range_response_timeout(request_id, cx);
        }
        cx.notify();
    }

    fn retry_page_range_delete(&mut self, cx: &mut Context<Self>) -> bool {
        if self.slideshow_active() || self.page_range_retry_budget == 0 {
            return false;
        }
        let Some((_, book_id, Some(delete_entries))) = self.pending_page_delete.clone() else {
            return false;
        };
        self.page_range_retry_budget -= 1;
        let request_id = self.next_request_id();
        self.send_ipc(ViewerToLibrary::RebuildSelectedImagesAsCbzAndNext {
            request_id,
            book_id,
            delete_entries,
        });
        let sent = self.pending_requests.contains_key(&request_id);
        if sent {
            self.page_range_rebuild_in_flight = true;
            self.page_range_delete_error = None;
            self.schedule_page_range_response_timeout(request_id, cx);
        } else {
            self.page_range_rebuild_in_flight = false;
            self.page_range_delete_error = Some("Library request could not be sent".into());
        }
        sent
    }

    fn set_spread(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_active()
            || self.close_after_reading_session.is_some()
            || self.retained_book_display.is_some()
        {
            return;
        }
        let selected_page = self
            .document
            .as_ref()
            .map(ViewerDocument::navigation_base_page);
        self.wait_for_slideshow_display();
        if let (Some(doc), Some(selected_page)) = (self.document.as_mut(), selected_page) {
            let next = next_spread_setting(&doc.spread_setting, doc.auto_spread_available());
            let path = doc.path.clone();
            doc.set_spread(next.clone(), selected_page);
            self.enqueue_document_visible_and_neighbors(cx);
            self.settings.set_spread_mode(path, next);
            cx.notify();
        }
    }

    fn toggle_cover_blank(&mut self, cx: &mut Context<Self>) {
        if self.slideshow_active()
            || self.close_after_reading_session.is_some()
            || self.retained_book_display.is_some()
        {
            return;
        }
        let selected_page = self
            .document
            .as_ref()
            .map(ViewerDocument::navigation_base_page);
        self.wait_for_slideshow_display();
        if let (Some(doc), Some(selected_page)) = (self.document.as_mut(), selected_page) {
            let value = !doc.cover_blank;
            let path = doc.path.clone();
            doc.set_cover_blank(value, selected_page);
            self.enqueue_document_visible_and_neighbors(cx);
            self.settings.set_cover_blank(path, value);
            cx.notify();
        }
    }

    fn set_quality_choice(&mut self, choice: Option<ViewerQuality>, cx: &mut Context<Self>) {
        if self.slideshow_active()
            || self.close_after_reading_session.is_some()
            || self.retained_book_display.is_some()
        {
            return;
        }
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        let path = doc.path.clone();
        let quality = choice.unwrap_or(self.app_settings.viewer_quality);
        let changed = doc.quality != quality;
        if changed {
            if let Some(doc) = self.document.as_mut() {
                doc.set_quality(quality);
            }
            self.wait_for_slideshow_display();
            self.clear_history_and_warmup_frames();
            self.enqueue_document_visible_and_neighbors(cx);
            self.refresh_committed_display_images();
        }
        self.settings.set_quality_override(path, choice);
        cx.notify();
    }

    fn set_slideshow_interval(&mut self, seconds: f32, cx: &mut Context<Self>) {
        if self.retained_book_display.is_some() {
            return;
        }
        if !SLIDESHOW_INTERVAL_CHOICES.contains(&seconds) {
            return;
        }
        let Some(path) = self.document.as_ref().map(|doc| doc.path.clone()) else {
            return;
        };
        let deadline = self.document.as_mut().and_then(|document| {
            document.set_slideshow_interval_secs(seconds, Instant::now());
            document.slideshow_next_at()
        });
        self.settings.set_slideshow_interval_secs(path, seconds);
        if let Some(deadline) = deadline {
            self.schedule_slideshow_tick(deadline, cx);
        }
        cx.notify();
    }

    fn set_direction_choice(&mut self, choice: Option<ReadingDirection>, cx: &mut Context<Self>) {
        if self.slideshow_active()
            || self.close_after_reading_session.is_some()
            || self.retained_book_display.is_some()
        {
            return;
        }
        let (path, direction, stable_display_page_order) = {
            let Some(doc) = self.document.as_mut() else {
                return;
            };
            let path = doc.path.clone();
            let direction = crate::domain::app_settings::effective_reading_direction(
                choice,
                self.app_settings.reading_direction,
            );
            doc.direction = direction;
            let stable_display_page_order = (doc.displayed_current == Some(doc.current)
                && !doc.visible_commit_pending())
            .then(|| (doc.current, doc.display_pages()));
            (path, direction, stable_display_page_order)
        };
        self.settings
            .set_reading_direction_override(path.clone(), choice);

        if let Some(snapshot) = self.last_display_snapshot.as_mut().filter(|snapshot| {
            crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, &path)
        }) {
            let stable_display_page_order = stable_display_page_order
                .filter(|(current, _)| *current == snapshot.displayed_page)
                .map(|(_, page_order)| page_order);
            let has_stable_display_page_order = stable_display_page_order.is_some();
            let mut page_order = stable_display_page_order.unwrap_or_else(|| {
                // While a move is pending, the snapshot is the displayed page set. Convert its
                // existing order back to physical order, then apply the shared direction rule.
                let mut page_order = snapshot
                    .pages
                    .iter()
                    .map(|page| page.page)
                    .collect::<Vec<_>>();
                apply_reading_direction_order(&mut page_order, snapshot.direction);
                page_order
            });
            if !has_stable_display_page_order {
                apply_reading_direction_order(&mut page_order, direction);
            }
            let page_positions = page_order
                .iter()
                .enumerate()
                .map(|(index, page)| (*page, index))
                .collect::<HashMap<_, _>>();
            snapshot.pages.sort_by_key(|page| {
                page_positions
                    .get(&page.page)
                    .copied()
                    .unwrap_or(usize::MAX)
            });
            snapshot.direction = direction;
        }
        cx.notify();
    }

    fn dispatch_shortcut(
        &mut self,
        shortcut: &ViewerShortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.delete_book_dialog_open || self.page_range_dialog_open {
            // GPUI dispatches bindings before the raw key capture.
            cx.propagate();
            return;
        }
        if self.dialogs.read(cx).contains_key(&shortcut.key) {
            cx.stop_propagation();
            return;
        }
        if window.focused(cx).is_some() && !self.focus.contains_focused(window, cx) {
            return;
        }
        if self.close_after_reading_session.is_some() {
            cx.stop_propagation();
            return;
        }
        let shortcut_key = shortcut.key.to_ascii_uppercase();
        let external_tool_index = enabled_external_tool_indices(&self.app_settings)
            .into_iter()
            .find(|index| {
                self.app_settings.external_tools[*index]
                    .shortcut
                    .as_char()
                    .to_string()
                    == shortcut_key
            });
        if self.retained_book_display.is_some()
            && (external_tool_index.is_some()
                || matches!(
                    shortcut.kind,
                    ViewerShortcutKind::ToggleSlideshow
                        | ViewerShortcutKind::MarkDeleteRange
                        | ViewerShortcutKind::DeletePageOrBook
                ))
        {
            cx.stop_propagation();
            return;
        }
        if self.slideshow_active() && external_tool_index.is_some() {
            cx.stop_propagation();
            return;
        }
        let page_navigation = matches!(
            shortcut.kind,
            ViewerShortcutKind::PreviousPage
                | ViewerShortcutKind::NextPage
                | ViewerShortcutKind::PreviousPageLogical
                | ViewerShortcutKind::NextPageLogical
                | ViewerShortcutKind::FirstPage
                | ViewerShortcutKind::LastPage
        );
        if self.viewport_transition_active()
            && (page_navigation
                || external_tool_index.is_some()
                || shortcut.kind == ViewerShortcutKind::ToggleFullscreen)
        {
            cx.stop_propagation();
            return;
        }
        if let Some(index) = external_tool_index {
            self.run_viewer_tool(index, cx);
            cx.stop_propagation();
            return;
        }

        let is_rtl = self
            .document
            .as_ref()
            .is_some_and(|document| document.direction == ReadingDirection::RightToLeft);
        match shortcut.kind {
            ViewerShortcutKind::PreviousPage => {
                self.navigate(is_rtl, Instant::now(), cx);
            }
            ViewerShortcutKind::NextPage => {
                self.navigate(!is_rtl, Instant::now(), cx);
            }
            ViewerShortcutKind::PreviousPageLogical => {
                self.navigate(false, Instant::now(), cx);
            }
            ViewerShortcutKind::NextPageLogical => {
                self.navigate(true, Instant::now(), cx);
            }
            ViewerShortcutKind::PreviousBook if self.has_library_capabilities() => {
                self.adjacent_book(-1, cx);
            }
            ViewerShortcutKind::NextBook if self.has_library_capabilities() => {
                self.adjacent_book(1, cx);
            }
            ViewerShortcutKind::FirstPage => {
                self.stop_slideshow();
                self.navigate_to_edge(false, Instant::now(), cx);
            }
            ViewerShortcutKind::LastPage => {
                self.stop_slideshow();
                self.navigate_to_edge(true, Instant::now(), cx);
            }
            ViewerShortcutKind::ToggleSlideshow => self.toggle_slideshow(cx),
            ViewerShortcutKind::MarkDeleteRange if self.can_delete_page_range() => {
                if self.delete_start.is_none() || self.delete_end.is_some() {
                    self.delete_start = None;
                    self.delete_end = None;
                    self.mark_delete_start(cx);
                } else {
                    self.mark_delete_end(cx);
                }
            }
            ViewerShortcutKind::DeletePageOrBook if self.has_library_capabilities() => {
                if self.delete_start.is_some() && self.delete_end.is_some() {
                    self.delete_selected_pages(cx, true);
                } else {
                    self.delete_book(cx);
                }
            }
            ViewerShortcutKind::EnterBoundaryPreview => self.enter_boundary_preview(cx),
            ViewerShortcutKind::Escape => {
                self.clear_boundary_preview();
                if self.delete_start.is_some() || self.delete_end.is_some() {
                    self.clear_delete_range_selection(cx);
                } else if self.opened_as_fullscreen {
                    self.close_viewer(window, cx);
                } else if self.fullscreen_target.is_some()
                    || self.fullscreen_toggle_pending
                    || window.is_fullscreen()
                {
                    self.request_fullscreen_state(false, window, cx);
                } else {
                    self.close_viewer(window, cx);
                }
            }
            ViewerShortcutKind::ToggleFullscreen => self.toggle_fullscreen(window, cx),
            _ => {}
        }
        cx.stop_propagation();
    }

    fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.to_ascii_lowercase();
        let focus_is_outside_viewer = window
            .focused(cx)
            .is_some_and(|_| !self.focus.contains_focused(window, cx));
        if focus_is_outside_viewer && !self.delete_book_dialog_open && !self.page_range_dialog_open
        {
            return;
        }
        if self.close_after_reading_session.is_some() {
            cx.stop_propagation();
            return;
        }
        if self.delete_book_dialog_open || self.page_range_dialog_open {
            cx.stop_propagation();
            if !self
                .dialogs
                .update(cx, |dialogs, _| dialogs.press_key(event))
                || self.page_range_rebuild_in_flight
            {
                return;
            }
            let dialog_focus = self.dialogs.read(cx).focus_handles();
            use crate::gpui_port::components::{cycle_dialog_focus_handles, focused_dialog_choice};

            if self.page_range_dialog_open {
                use PageRangeDeleteChoice::{Cancel, Confirm};
                match key.as_str() {
                    "escape" => self.activate_page_range_choice(Cancel, window, cx),
                    "arrowleft" | "left" if self.page_range_confirm_enabled() => {
                        self.page_range_delete_choice = Confirm;
                        window.focus(&dialog_focus.range_confirm, cx);
                        cx.notify();
                    }
                    "arrowright" | "right" => {
                        self.page_range_delete_choice = Cancel;
                        window.focus(&dialog_focus.range_cancel, cx);
                        cx.notify();
                    }
                    "tab" => {
                        let handles = [
                            &dialog_focus.range_title_close,
                            &dialog_focus.range_confirm,
                            &dialog_focus.range_cancel,
                        ];
                        let without_confirm =
                            [&dialog_focus.range_title_close, &dialog_focus.range_cancel];
                        let enabled_handles: &[&FocusHandle] = if self.page_range_confirm_enabled()
                        {
                            &handles
                        } else {
                            &without_confirm
                        };
                        cycle_dialog_focus_handles(
                            enabled_handles,
                            event.keystroke.modifiers.shift,
                            0,
                            window,
                            cx,
                        );
                    }
                    "enter" | "space" => {
                        let choice = focused_dialog_choice(
                            window,
                            &[
                                (&dialog_focus.range_confirm, Confirm),
                                (&dialog_focus.range_cancel, Cancel),
                                (&dialog_focus.range_title_close, Cancel),
                            ],
                            self.page_range_delete_choice,
                        );
                        self.activate_page_range_choice(choice, window, cx);
                    }
                    _ => {}
                }
                return;
            }

            use ViewerDeleteChoice::{Cancel, DeleteAndClose, DeleteAndNext};
            match key.as_str() {
                "escape" => self.activate_delete_book_choice(Cancel, window, cx),
                "arrowleft" | "left" | "arrowright" | "right" => {
                    self.move_delete_choice(matches!(key.as_str(), "arrowright" | "right"));
                    let focus = match self.delete_book_choice {
                        DeleteAndClose => &dialog_focus.delete_and_close,
                        DeleteAndNext => &dialog_focus.delete_and_next,
                        Cancel => &dialog_focus.delete_cancel,
                    };
                    window.focus(focus, cx);
                    cx.notify();
                }
                "tab" => {
                    let handles = [
                        &dialog_focus.delete_title_close,
                        &dialog_focus.delete_and_close,
                        &dialog_focus.delete_and_next,
                        &dialog_focus.delete_cancel,
                    ];
                    cycle_dialog_focus_handles(
                        &handles,
                        event.keystroke.modifiers.shift,
                        0,
                        window,
                        cx,
                    );
                }
                "enter" | "space" => {
                    let choice = focused_dialog_choice(
                        window,
                        &[
                            (&dialog_focus.delete_and_close, DeleteAndClose),
                            (&dialog_focus.delete_and_next, DeleteAndNext),
                            (&dialog_focus.delete_cancel, Cancel),
                            (&dialog_focus.delete_title_close, Cancel),
                        ],
                        self.delete_book_choice,
                    );
                    self.activate_delete_book_choice(choice, window, cx);
                }
                _ => {}
            }
            return;
        }
        let unmodified = !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift;
        if event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
            && key == "c"
            && crate::gpui_port::components::copy_text_selection(window, cx)
        {
            return;
        }
        if self.retained_book_display.is_some() && matches!(key.as_str(), "space" | "m" | "delete")
        {
            cx.stop_propagation();
            return;
        }
        if !unmodified {
            return;
        }
        let shortcut_key = key.to_ascii_uppercase();
        if let Some(index) = enabled_external_tool_indices(&self.app_settings)
            .into_iter()
            .find(|index| {
                self.app_settings.external_tools[*index]
                    .shortcut
                    .as_char()
                    .to_string()
                    == shortcut_key
            })
        {
            if self.retained_book_display.is_some() || self.viewport_transition_active() {
                cx.stop_propagation();
                return;
            }
            // Fixed Viewer shortcuts are dispatched by GPUI Actions. Running
            // the dynamic-key fallback here as well would execute a matching
            // external tool twice on those keys.
            if matches!(key.as_str(), "a" | "d" | "w" | "s" | "m") {
                return;
            }
            self.run_viewer_tool(index, cx);
        }
    }

    fn consume_wheel_delta(&mut self, delta_y: f32, now: Instant, cx: &mut Context<Self>) {
        if self.close_after_reading_session.is_some() {
            self.wheel_accum = 0.0;
            return;
        }
        if delta_y.abs() <= f32::EPSILON {
            return;
        }
        if self.delete_book_dialog_open || self.page_range_dialog_open {
            self.wheel_accum = 0.0;
            return;
        }
        if self
            .wheel_last_at
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_millis(60))
        {
            self.wheel_accum = 0.0;
            return;
        }
        self.wheel_accum += delta_y;
        if self.wheel_accum.abs() < 12. {
            return;
        }
        let forward = self.wheel_accum < 0.0;
        self.wheel_accum = 0.0;
        self.wheel_last_at = self.navigate(forward, now, cx).then_some(now);
    }

    fn wheel(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        if self.delete_book_dialog_open
            || self.page_range_dialog_open
            || self.active_filter_context_menu.is_some()
            || self.viewport_transition_active()
            || window
                .focused(cx)
                .is_some_and(|_| !self.focus.contains_focused(window, cx))
        {
            self.wheel_accum = 0.0;
            return;
        }
        if event.modifiers.secondary(cx) {
            return;
        }
        if event.touch_phase != gpui_kit::TouchPhase::Moved {
            return;
        }
        let now = Instant::now();
        let (delta_x, mut delta_y) = match event.delta {
            ScrollDelta::Pixels(p) => (p.x / px(1.), p.y / px(1.)),
            ScrollDelta::Lines(p) => (
                p.x * VIEWER_WHEEL_LINE_SCROLL_SPEED,
                p.y * VIEWER_WHEEL_LINE_SCROLL_SPEED,
            ),
        };
        if event.modifiers.shift && !event.modifiers.alt {
            delta_y = 0.0;
        } else if !event.modifiers.shift && event.modifiers.alt {
            delta_y += delta_x;
        }
        if delta_y.abs() > f32::EPSILON {
            cx.stop_propagation();
        }
        self.consume_wheel_delta(delta_y, now, cx);
    }

    fn advance_visible_animations(&mut self, cx: &mut Context<Self>) {
        if self.viewport_transition_active() {
            self.animation_tick_due = None;
            return;
        }
        let now = Instant::now();
        let pages = self
            .document
            .as_ref()
            .map(ViewerDocument::visible_pages)
            .unwrap_or_default();
        let allow_stream_requests = self.document.as_ref().is_some_and(|document| {
            !document.navigation_mode_follow_latest() && document.can_request_animation_streams()
        });
        let mut requests = Vec::new();
        let mut frame_changed = false;
        if let Some(document) = self.document.as_mut() {
            for page in &pages {
                let revision_before = document.animation_revision(*page);
                if let Some(restart) = document.advance_animation(*page, now, allow_stream_requests)
                {
                    requests.push((*page, restart));
                }
                frame_changed |= revision_before != document.animation_revision(*page);
            }
            for (page, restart) in requests {
                document.request_animation_stream(page, restart);
            }
        }
        if frame_changed && self.refresh_committed_display_images() {
            cx.notify();
        }
        let due = self.document.as_ref().and_then(|document| {
            pages
                .iter()
                .filter_map(|page| document.animation_deadline(*page, allow_stream_requests))
                .min()
        });
        if due == self.animation_tick_due {
            return;
        }
        self.animation_tick_due = due;
        let Some(due) = due else {
            return;
        };
        let delay = due.saturating_duration_since(Instant::now());
        cx.spawn(async move |weak: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let _ = weak.update(cx, |this, cx| {
                if this.animation_tick_due == Some(due) {
                    this.animation_tick_due = None;
                    this.advance_visible_animations(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn resolve_cached_history_or_warmup(
        &mut self,
        page: u32,
        requirement: Option<DisplayRequirement>,
        page_has_error: bool,
    ) -> Option<(
        Arc<RenderImage>,
        &'static str,
        PageRenderSignatureKey,
        L1FrameRevision,
    )> {
        let document = self.document.as_ref()?;
        let history_key = requirement
            .and_then(|requirement| {
                Self::best_cached_frame_key(
                    document,
                    self.open_generation,
                    &self.l1_frames.history_frames,
                    &self.l1_frames.history_frame_cost,
                    &self.l1_frames.history_frame_revision,
                    page,
                    requirement,
                )
            })
            .or_else(|| {
                if !page_has_error {
                    return None;
                }
                self.l1_frames
                    .history_frame_revision
                    .iter()
                    .filter_map(|(key, revision)| {
                        (key.page == page
                            && revision.open_generation == self.open_generation
                            && document
                                .frame_content_revision(*key)
                                .is_none_or(|current| current == revision.content_revision))
                        .then_some(*key)
                    })
                    .max_by_key(|key| {
                        (key.render_signature.target_w, key.render_signature.target_h)
                    })
            });
        let warmup_key = requirement.and_then(|requirement| {
            Self::best_cached_frame_key(
                document,
                self.open_generation,
                &self.l1_frames.warmup_frames,
                &self.l1_frames.warmup_frame_cost,
                &self.l1_frames.warmup_frame_revision,
                page,
                requirement,
            )
        });
        let history_rank = history_key.and_then(|key| {
            requirement.and_then(|requirement| {
                page_render_signature_rank(
                    page,
                    key.render_signature,
                    page,
                    requirement,
                    self.l1_frames
                        .history_frame_cost
                        .get(&key)
                        .copied()
                        .unwrap_or_default(),
                )
                .map(|rank| (key, rank))
            })
        });
        let warmup_rank = warmup_key.and_then(|key| {
            requirement.and_then(|requirement| {
                page_render_signature_rank(
                    page,
                    key.render_signature,
                    page,
                    requirement,
                    self.l1_frames
                        .warmup_frame_cost
                        .get(&key)
                        .copied()
                        .unwrap_or_default(),
                )
                .map(|rank| (key, rank))
            })
        });

        if let Some((key, _)) = history_rank
            && warmup_rank.is_none_or(|(_, warm_rank)| {
                history_rank.is_some_and(|(_, history_rank)| history_rank <= warm_rank)
            })
        {
            let revision = self.l1_frames.history_frame_revision.get(&key).copied()?;
            let image = self.l1_frames.history_frames.peek(&key).cloned()?;
            return Some((image, "history", key, revision));
        }
        if let Some((key, _)) = warmup_rank
            && let Some((warm, warm_revision)) = self.take_warmup_frame(key)
        {
            if let Some(revision) = warm_revision
                && revision.open_generation == self.open_generation
            {
                let image = self.insert_history_frame(warm, revision, key);
                return Some((image, "future", key, revision));
            }
            self.l1_frames.pending_frame_drops.push(warm);
        }
        None
    }

    fn invalidate_l1_page_after_content_replacement(
        &mut self,
        page: u32,
        key: PageRenderSignatureKey,
        current_content_revision: u64,
    ) -> bool {
        let previous_revision_is_stale = self
            .l1_frames
            .history_frame_revision
            .get(&key)
            .or_else(|| self.l1_frames.warmup_frame_revision.get(&key))
            .or_else(|| {
                self.l1_frames
                    .visible_oversize_frames
                    .get(&key)
                    .map(|(revision, _)| revision)
            })
            .copied()
            .is_some_and(|revision| {
                revision.open_generation == self.open_generation
                    && revision.content_revision != current_content_revision
            });
        if !previous_revision_is_stale {
            return false;
        }

        let history_keys = self
            .l1_frames
            .history_frames
            .iter()
            .filter_map(|(key, _)| (key.page == page).then_some(*key))
            .collect::<Vec<_>>();
        let warmup_keys = self
            .l1_frames
            .warmup_frames
            .iter()
            .filter_map(|(key, _)| (key.page == page).then_some(*key))
            .collect::<Vec<_>>();
        let oversize_keys = self
            .l1_frames
            .visible_oversize_frames
            .keys()
            .filter_map(|key| (key.page == page).then_some(*key))
            .collect::<Vec<_>>();
        for key in history_keys {
            self.remove_history_frame_key(key);
        }
        for key in warmup_keys {
            self.remove_warmup_frame_key(key);
        }
        for key in oversize_keys {
            if let Some((_, image)) = self.l1_frames.visible_oversize_frames.remove(&key) {
                self.l1_frames.pending_frame_drops.push(image);
            }
        }

        true
    }

    fn resolve_page_image(&mut self, page: u32) -> ResolvedViewerPage {
        let page_has_error = self
            .document
            .as_ref()
            .is_some_and(|document| document.errors.contains_key(&page));
        let is_animated = self
            .document
            .as_ref()
            .is_some_and(|document| document.is_animated_page(page));
        let mut signature = self
            .document
            .as_ref()
            .and_then(|document| document.display_frame_signature(page));
        let source_content_revision = if is_animated {
            None
        } else {
            signature.and_then(|key| {
                self.document
                    .as_ref()
                    .and_then(|document| document.frame_content_revision(key))
            })
        };
        if let (Some(signature), Some(content_revision)) = (signature, source_content_revision) {
            self.invalidate_l1_page_after_content_replacement(page, signature, content_revision);
        }
        let page_revision = self
            .document
            .as_ref()
            .map(|document| document.page_revision(page));
        let animation_revision = self
            .document
            .as_ref()
            .and_then(|document| document.animation_revision(page));
        let requirement = self
            .document
            .as_ref()
            .map(|document| document.display_requirement(page));
        let cached_image = if is_animated {
            None
        } else {
            self.resolve_cached_history_or_warmup(page, requirement, page_has_error)
        };
        let mut revision = cached_image.as_ref().map(|(_, _, _, revision)| *revision);
        if let Some((_, _, cached_signature, _)) = cached_image.as_ref() {
            signature = Some(*cached_signature);
        }
        if revision.is_none() && !is_animated {
            revision = signature.and_then(|key| {
                self.document
                    .as_ref()
                    .and_then(|document| self.frame_revision_for_key(document, key))
            });
        }
        let content_revision = if is_animated {
            None
        } else {
            revision
                .map(|revision| revision.content_revision)
                .or(source_content_revision)
        };
        let mut source = cached_image
            .as_ref()
            .map_or("worker_wait", |(_, source, _, _)| *source);
        let mut image = cached_image.map(|(image, _, _, _)| image);
        if image.is_none()
            && !page_has_error
            && let (Some(revision), Some(signature)) = (revision, signature)
            && let Some((cached_revision, cached_image)) =
                self.l1_frames.visible_oversize_frames.get(&signature)
            && *cached_revision == revision
        {
            image = Some(cached_image.clone());
            source = "history";
        }
        if image.is_some()
            && let Some(signature) = signature
            && self
                .l1_frames
                .visible_oversize_frames
                .get(&signature)
                .is_some_and(|(_, oversize)| {
                    image.as_ref().is_some_and(|image| image.id != oversize.id)
                })
            && let Some((_, oversize)) = self.l1_frames.visible_oversize_frames.remove(&signature)
        {
            self.l1_frames.pending_frame_drops.push(oversize);
        }
        if image.is_some() || page_has_error {
            self.discard_unkeyed_visible_frame(page);
        }
        if image.is_none() && !page_has_error {
            let animation = self.document.as_ref().and_then(|document| {
                let frame = document.animation_frame(page)?;
                let key = AnimationVisibleFrameKey {
                    open_generation: self.open_generation,
                    document_session_id: self.document_session_id,
                    document_generation: document.generation,
                    page_revision: document.page_revision(page),
                    animation_revision: document.animation_revision(page)?,
                    viewport: self.target_viewport,
                    max_texture_side: self.max_texture_side,
                };
                let cached = self
                    .l1_frames
                    .animation_visible_frames
                    .get(&page)
                    .filter(|(cached_key, _)| *cached_key == key)
                    .map(|(_, image)| Arc::clone(image));
                let rendered = cached.clone().map(Ok).unwrap_or_else(|| {
                    render_image_borrowed(std::slice::from_ref(frame), self.max_texture_side)
                });
                Some((key, rendered, cached.is_some()))
            });
            if let Some((key, rendered, cached)) = animation {
                self.discard_unkeyed_visible_frame(page);
                if !cached {
                    self.discard_animation_visible_frame(page);
                }
                if let Ok(rendered_image) = rendered {
                    if !cached {
                        self.l1_frames
                            .animation_visible_frames
                            .insert(page, (key, rendered_image.clone()));
                    }
                    image = Some(rendered_image);
                    source = "animation";
                }
            } else {
                self.discard_animation_visible_frame(page);
                let frames = self
                    .document
                    .as_ref()
                    .and_then(|document| document.display_frames(page));
                if let Some(frames) = frames {
                    let frame_identity = Arc::downgrade(&frames);
                    let identity_matches = self
                        .l1_frames
                        .unkeyed_visible_frames
                        .get(&page)
                        .is_some_and(|fallback| fallback.frames.ptr_eq(&frame_identity));
                    if !identity_matches {
                        self.discard_unkeyed_visible_frame(page);
                    }
                    let keyed_display = revision.zip(signature);
                    let cached_image = if keyed_display.is_some() {
                        self.take_unkeyed_visible_frame(page)
                            .and_then(|fallback| fallback.image)
                    } else {
                        self.l1_frames
                            .unkeyed_visible_frames
                            .get(&page)
                            .and_then(|fallback| fallback.image.clone())
                    };
                    let rendered_result = if let Some(cached_image) = cached_image {
                        source = "history";
                        Ok(cached_image)
                    } else {
                        source = if self
                            .document
                            .as_ref()
                            .is_some_and(|document| document.was_display_result_page(page))
                        {
                            "new_decode"
                        } else if self
                            .document
                            .as_ref()
                            .is_some_and(|document| document.has_display_frame(page))
                        {
                            "l2_hit"
                        } else {
                            "new_decode"
                        };
                        render_image_shared(frames, self.max_texture_side)
                    };
                    if let Ok(rendered_image) = rendered_result {
                        if let Some((revision, signature)) = keyed_display {
                            let rendered_bytes = render_image_byte_cost(&rendered_image);
                            let over_budget = rendered_bytes > self.l1_frames.history_budget_bytes;
                            let rendered_image =
                                self.insert_history_frame(rendered_image, revision, signature);
                            if over_budget
                                && let Some((_, replaced)) = self
                                    .l1_frames
                                    .visible_oversize_frames
                                    .insert(signature, (revision, rendered_image.clone()))
                            {
                                self.l1_frames.pending_frame_drops.push(replaced);
                            }
                            image = Some(rendered_image);
                        } else {
                            self.l1_frames.unkeyed_visible_frames.insert(
                                page,
                                UnkeyedVisibleFrame {
                                    frames: frame_identity,
                                    image: Some(rendered_image.clone()),
                                },
                            );
                            image = Some(rendered_image);
                        }
                    }
                }
            }
        }
        if image.is_none() {
            source = "worker_wait";
        }
        ResolvedViewerPage {
            page,
            image,
            source,
            signature,
            revision,
            page_revision,
            content_revision,
            animation_revision,
        }
    }

    fn mark_warmup_image_painted(
        &mut self,
        key: PageRenderSignatureKey,
        image_id: usize,
        open_generation: u64,
        source: &Path,
        cx: &mut Context<Self>,
    ) {
        if open_generation == self.open_generation
            && self
                .document
                .as_ref()
                .is_some_and(|document| document.path.as_path() == source)
            && self
                .l1_frames
                .warmup_frames
                .peek(&key)
                .is_some_and(|image| image.id.0 == image_id)
            && self.l1_frames.painted_warmup_image_ids.insert(image_id)
        {
            cx.notify();
        }
    }

    fn handle_gpu_upload_success(&mut self, key: &GpuUploadFailureKey, cx: &mut Context<Self>) {
        if key.open_generation != self.open_generation || key.viewport != self.target_viewport {
            return;
        }
        if self
            .l1_frames
            .gpu_upload_failure_attempts
            .remove(key)
            .is_some()
            || self
                .l1_frames
                .gpu_upload_terminal_errors
                .remove(key)
                .is_some()
        {
            self.schedule_gpu_warmup_reconcile(cx);
            cx.notify();
        }
    }

    fn is_current_display_upload_target(
        &self,
        key: &GpuUploadFailureKey,
        image: &Arc<RenderImage>,
    ) -> bool {
        if key.open_generation != self.open_generation
            || key.viewport != self.target_viewport
            || key.image_id != image.id.0
        {
            return false;
        }
        let snapshot = self.retained_book_display.as_ref().or_else(|| {
            let document = self.document.as_ref()?;
            self.last_display_snapshot.as_ref().filter(|snapshot| {
                crate::util::path_eq::paths_equivalent_for_selection(
                    &snapshot.source,
                    &document.path,
                )
            })
        });
        snapshot.is_some_and(|snapshot| {
            crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, &key.source)
                && snapshot.pages.iter().any(|page| {
                    page.page == key.page
                        && page.image.as_ref().is_some_and(|current| {
                            current.id.0 == key.image_id && Arc::ptr_eq(current, image)
                        })
                        && page
                            .signature
                            .as_ref()
                            .map(|signature| signature.render_signature)
                            == key.signature
                        && page.content_revision == key.content_revision
                })
        })
    }

    fn handle_gpu_upload_failure(
        &mut self,
        key: GpuUploadFailureKey,
        image: Arc<RenderImage>,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key.open_generation != self.open_generation
            || key.viewport != self.target_viewport
            || key.image_id != image.id.0
        {
            return;
        }
        self.l1_frames.painted_warmup_image_ids.remove(&image.id.0);
        let attempt = self
            .l1_frames
            .gpu_upload_failure_attempts
            .get(&key)
            .copied()
            .unwrap_or_default();
        if attempt == 0 {
            self.l1_frames
                .gpu_upload_failure_attempts
                .insert(key.clone(), 1);
            self.evict_l1_images_for_upload_retry(image.id.0, window);
        } else if attempt == 1 {
            self.l1_frames
                .gpu_upload_failure_attempts
                .insert(key.clone(), 2);
            let future_key = self
                .l1_frames
                .warmup_frames
                .iter()
                .find_map(|(frame_key, image)| (image.id.0 == key.image_id).then_some(*frame_key));
            if let Some(frame_key) = future_key {
                if let Some(input_revision) = key.content_revision
                    && self
                        .l1_frames
                        .gpu_warmup_upload_failures
                        .insert((frame_key, input_revision))
                {
                    self.gpu_warmup_failure_revision =
                        self.gpu_warmup_failure_revision.wrapping_add(1);
                }
                self.remove_warmup_frame_key(frame_key);
            }
            self.l1_frames
                .gpu_upload_terminal_errors
                .insert(key.clone(), error.clone());
            window.push_notification(
                Notification::error(format!(
                    "GPU image upload failed on page {}: {error}",
                    key.page + 1
                ))
                .id::<ViewerGpuUploadNotification>()
                .autohide(false),
                cx,
            );
            self.schedule_gpu_warmup_reconcile(cx);
        } else {
            return;
        }
        cx.notify();
    }

    fn evict_l1_images_for_upload_retry(&mut self, failed_image_id: usize, window: &mut Window) {
        // Keep the visible history and fallback frames stable. Future warmup is
        // the lowest-priority L1 content and is sufficient to make room here.
        self.gpu_warmup_reconcile_scheduled = None;
        let warmup_keys = self
            .l1_frames
            .warmup_frames
            .iter()
            .filter_map(|(key, image)| (image.id.0 != failed_image_id).then_some(*key))
            .collect::<Vec<_>>();
        for key in warmup_keys {
            self.remove_warmup_frame_key(key);
        }
        self.release_pending_frame_images(window);
    }

    fn favorite_state_for_path(&self, path: &Path) -> (ViewerFavoriteState, bool) {
        if let Some((_, previous)) = self
            .pending_requests
            .iter()
            .filter_map(|(request_id, request)| match request {
                PendingViewerRequest::Favorite {
                    path: pending_path,
                    previous,
                    ..
                } if crate::util::path_eq::paths_equivalent_for_selection(pending_path, path) => {
                    Some((*request_id, *previous))
                }
                _ => None,
            })
            .min_by_key(|(request_id, _)| *request_id)
        {
            return (previous, true);
        }
        if self.favorite_state_path.as_ref().is_some_and(|state_path| {
            crate::util::path_eq::paths_equivalent_for_selection(state_path, path)
        }) {
            (self.favorite_state, false)
        } else {
            (ViewerFavoriteState::Unknown, false)
        }
    }

    fn favorite_display_state_for_snapshot(&self, path: &Path) -> (ViewerFavoriteState, bool) {
        let active_state = self.favorite_state_for_path(path);
        let has_active_state = self.favorite_state_path.as_ref().is_some_and(|state_path| {
            crate::util::path_eq::paths_equivalent_for_selection(state_path, path)
        });
        if has_active_state || active_state.1 {
            return active_state;
        }
        self.last_display_snapshot
            .as_ref()
            .filter(|snapshot| {
                crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, path)
            })
            .or_else(|| {
                self.retained_book_display.as_ref().filter(|snapshot| {
                    crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, path)
                })
            })
            .map(|snapshot| (snapshot.favorite_state, snapshot.favorite_pending))
            .unwrap_or(active_state)
    }

    fn refresh_favorite_display_snapshots(&mut self, path: &Path) {
        let (favorite_state, favorite_pending) = self.favorite_state_for_path(path);
        for snapshot in [
            self.last_display_snapshot.as_mut(),
            self.retained_book_display.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            if crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, path) {
                snapshot.favorite_state = favorite_state;
                snapshot.favorite_pending = favorite_pending;
            }
        }
    }

    fn settle_favorite_display_snapshot(&mut self, path: &Path, state: ViewerFavoriteState) {
        self.set_favorite_state_for_path(path, state);
    }

    fn cancel_favorite_requests_for_path(&mut self, path: &Path) {
        let request_ids = self
            .pending_requests
            .iter()
            .filter_map(|(request_id, request)| match request {
                PendingViewerRequest::Favorite {
                    path: pending_path, ..
                } if crate::util::path_eq::paths_equivalent_for_selection(pending_path, path) => {
                    Some(*request_id)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        for request_id in request_ids {
            self.pending_requests.remove(&request_id);
        }
    }

    fn set_favorite_state_for_path(&mut self, path: &Path, state: ViewerFavoriteState) {
        // A response can still be valid for the retained book while a different book is the
        // active operation target. Update the active value only when its path still matches;
        // matching snapshots are the bounded per-book storage for retained display state.
        if self.favorite_state_path.as_ref().is_some_and(|state_path| {
            crate::util::path_eq::paths_equivalent_for_selection(state_path, path)
        }) {
            self.favorite_state = state;
        }
        let favorite_pending = self.pending_requests.values().any(|request| {
            matches!(
                request,
                PendingViewerRequest::Favorite { path: pending_path, .. }
                    if crate::util::path_eq::paths_equivalent_for_selection(pending_path, path)
            )
        });
        for snapshot in [
            self.last_display_snapshot.as_mut(),
            self.retained_book_display.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            if crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, path) {
                snapshot.favorite_state = state;
                snapshot.favorite_pending = favorite_pending;
            }
        }
    }

    fn set_current_favorite_state_for_path(&mut self, path: &Path, state: ViewerFavoriteState) {
        // Authoritative NavigateTo / ViewerState metadata selects the current book's state
        // scope. Toggle responses use the path-scoped setter above instead.
        self.favorite_state = state;
        self.favorite_state_path = Some(path.to_path_buf());
        self.refresh_favorite_display_snapshots(path);
    }

    fn cancel_favorite_requests_on_disconnect(&mut self) -> bool {
        let pending = self
            .pending_requests
            .iter()
            .filter_map(|(request_id, request)| match request {
                PendingViewerRequest::Favorite { path, previous, .. } => {
                    Some((*request_id, path.clone(), *previous))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut pending = pending;
        pending.sort_by_key(|(request_id, _, _)| *request_id);
        for (request_id, _, _) in &pending {
            self.pending_requests.remove(request_id);
        }
        let active_path = self.favorite_state_path.clone();
        let active_request_failed = active_path.as_ref().is_some_and(|active_path| {
            pending.iter().any(|(_, path, _)| {
                crate::util::path_eq::paths_equivalent_for_selection(path, active_path)
            })
        });
        for (_, path, previous) in &pending {
            self.settle_favorite_display_snapshot(path, *previous);
        }
        if active_request_failed {
            self.favorite_state = ViewerFavoriteState::Unknown;
        }
        !pending.is_empty()
    }

    fn make_display_snapshot(
        &self,
        document: &ViewerDocument,
        pages: &[ResolvedViewerPage],
        leading_cover_blank: bool,
        language: UiLanguage,
    ) -> Option<ViewerDisplaySnapshot> {
        let displayed_page = document.displayed_current?;
        if pages.is_empty() || pages.iter().any(|page| page.image.is_none()) {
            return None;
        }
        let source = document.path.clone();
        let book_title = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let book_settings = self.settings.get(&source);
        let (favorite_state, favorite_pending) = self.favorite_display_state_for_snapshot(&source);
        Some(ViewerDisplaySnapshot {
            source,
            pages: pages.to_vec(),
            book_title,
            page_title: document.toolbar_title(displayed_page, tr(language, TextKey::BlankPage)),
            progress_label: viewer_page_label(document, displayed_page, language),
            displayed_page,
            page_count: document.page_count,
            direction: document.direction,
            leading_cover_blank,
            library_actions_available: self.has_library_capabilities(),
            favorite_state,
            favorite_pending,
            spread_setting: document.spread_setting.clone(),
            cover_blank: document.cover_blank,
            reading_direction_override: book_settings.reading_direction_override,
            global_reading_direction: self.app_settings.reading_direction,
            quality_override: book_settings.quality_override,
            slideshow_active: document.slideshow_active(),
            slideshow_interval_secs: document.slideshow_interval_secs(),
            delete_start: self.delete_start,
            delete_end: self.delete_end,
            help_boundary_preview_direction: document.boundary_preview_direction(),
        })
    }

    /// Refresh the images in the already committed display without replaying
    /// page-commit side effects. This is driven by coordinator events (worker,
    /// cache, viewport, and animation updates), never by Canvas rendering.
    fn refresh_committed_display_images(&mut self) -> bool {
        if self.retained_book_display.is_some() {
            return false;
        }
        let Some((source, displayed_page, old_pages)) =
            self.last_display_snapshot.as_ref().map(|snapshot| {
                (
                    snapshot.source.clone(),
                    snapshot.displayed_page,
                    snapshot.pages.clone(),
                )
            })
        else {
            return false;
        };
        let Some(document) = self.document.as_ref() else {
            return false;
        };
        if !crate::util::path_eq::paths_equivalent_for_selection(&source, &document.path)
            || document.current != displayed_page
            || document.displayed_current != Some(displayed_page)
            || document.visible_commit_pending()
        {
            return false;
        }
        let generation = (
            self.document_session_id,
            self.open_generation,
            document.generation,
        );
        let pages = old_pages
            .iter()
            .map(|page| self.resolve_page_image(page.page))
            .collect::<Vec<_>>();
        if pages.iter().any(|page| page.image.is_none())
            || self.document.as_ref().is_none_or(|document| {
                (
                    self.document_session_id,
                    self.open_generation,
                    document.generation,
                ) != generation
                    || document.current != displayed_page
                    || document.displayed_current != Some(displayed_page)
                    || document.visible_commit_pending()
            })
        {
            return false;
        }

        let mut changed = false;
        for (old, new) in old_pages.iter().zip(&pages) {
            let old_image_id = old.image.as_ref().map(|image| image.id.0);
            let new_image_id = new.image.as_ref().map(|image| image.id.0);
            if old.page != new.page
                || old_image_id != new_image_id
                || old.signature != new.signature
                || old.content_revision != new.content_revision
                || old.animation_revision != new.animation_revision
            {
                changed = true;
            }
        }
        if let Some(snapshot) = self.last_display_snapshot.as_mut() {
            snapshot.pages = pages;
        }
        changed
    }

    /// Commit decoded viewer state before building the element tree. GPUI owns
    /// image upload during painting; Atlas residency is not a document commit
    /// condition.
    fn reconcile_display_state(&mut self, cx: &mut Context<Self>) -> bool {
        self.advance_visible_animations(cx);
        let placeholder_was_visible = self.pending_placeholder_visible;
        self.update_pending_placeholder(Instant::now(), cx);
        if self.pending_placeholder_visible != placeholder_was_visible {
            cx.notify();
        }
        let (target_pages, leading_cover_blank, generation) = {
            let Some(document) = self.document.as_ref() else {
                return false;
            };
            let pages = document.display_pages();
            let has_error = pages.iter().any(|page| document.errors.contains_key(page));
            let should_commit = document.displayed_current != Some(document.current)
                || document.visible_commit_pending();
            if pages.is_empty() || has_error || !should_commit {
                return false;
            }
            let l1_resolves_target = pages
                .iter()
                .all(|page| self.has_suitable_cached_frame(document, *page));
            if document.has_pending_interactive_group() && !l1_resolves_target {
                return false;
            }
            (
                pages,
                document.leading_cover_blank_spread_for(document.current),
                (
                    self.document_session_id,
                    self.open_generation,
                    document.generation,
                    document.current,
                ),
            )
        };

        if target_pages.iter().any(|page| {
            self.document.as_ref().is_none_or(|document| {
                !(document.has_display_frame(*page)
                    || document.animation_frame(*page).is_some()
                    || self.has_suitable_cached_frame(document, *page))
            })
        }) {
            return false;
        }
        let resolved_pages = target_pages
            .iter()
            .map(|page| self.resolve_page_image(*page))
            .collect::<Vec<_>>();
        if resolved_pages.iter().any(|page| page.image.is_none()) {
            return false;
        }
        if self.document.as_ref().is_none_or(|document| {
            (
                self.document_session_id,
                self.open_generation,
                document.generation,
                document.current,
            ) != generation
        }) {
            return false;
        }

        let retired_book_path = self
            .retained_book_display
            .as_ref()
            .map(|snapshot| snapshot.source.clone());
        let committed_book_path = self.document.as_ref().map(|document| document.path.clone());
        let gpu_cache_hits = self
            .document
            .as_ref()
            .map(|document| self.gpu_cache_hits_for_display(document))
            .unwrap_or_default();
        let Some(document) = self.document.as_mut() else {
            return false;
        };
        document.commit_target_display();
        document.record_visible_display(&gpu_cache_hits, true);
        self.touch_visible_history_frames(&target_pages);
        if !self.viewport_transition_active()
            && let Some(document) = self.document.as_mut()
        {
            document.start_visible_animation_streams_if_inactive();
        }
        self.advance_visible_animations(cx);
        if let Some(snapshot) = self.document.as_ref().and_then(|document| {
            self.make_display_snapshot(
                document,
                &resolved_pages,
                leading_cover_blank,
                self.app_settings.ui_language,
            )
        }) {
            self.last_display_snapshot = Some(snapshot);
        }
        self.retained_book_display = None;
        self.refresh_committed_display_images();
        if let (Some(retired_path), Some(committed_path)) = (retired_book_path, committed_book_path)
            && !crate::util::path_eq::paths_equivalent_for_selection(&retired_path, &committed_path)
        {
            self.cancel_favorite_requests_for_path(&retired_path);
        }
        self.pending_placeholder_target = None;
        self.pending_placeholder_after = None;
        self.pending_placeholder_visible = false;
        self.arm_slideshow_after_committed_display(cx);
        self.schedule_gpu_warmup_reconcile(cx);
        cx.notify();
        true
    }

    fn prepare_viewer_pages(&self) -> PreparedViewerPages {
        let viewport = self.target_viewport;
        if let Some(snapshot) = self.retained_book_display.as_ref() {
            let target_error = self.document.as_ref().and_then(|document| {
                document
                    .display_pages()
                    .iter()
                    .find_map(|page| document.errors.get(page).cloned())
            });
            return PreparedViewerPages {
                target_error,
                target_ready: false,
                keep_previous_display: true,
                pending_placeholder_visible: false,
                display_pages: snapshot.pages.clone(),
                leading_cover_blank: snapshot.leading_cover_blank,
                direction: snapshot.direction,
                viewport,
                retained_book_display: true,
            };
        }
        let Some(document) = self.document.as_ref() else {
            return PreparedViewerPages {
                target_error: self.open_error.clone(),
                target_ready: false,
                keep_previous_display: false,
                pending_placeholder_visible: false,
                display_pages: Vec::new(),
                leading_cover_blank: false,
                direction: ReadingDirection::LeftToRight,
                viewport,
                retained_book_display: false,
            };
        };

        let target_error = document
            .display_pages()
            .iter()
            .find_map(|page| document.errors.get(page).cloned());
        let committed_snapshot = self.last_display_snapshot.as_ref().filter(|snapshot| {
            crate::util::path_eq::paths_equivalent_for_selection(&snapshot.source, &document.path)
        });
        let target_ready = target_error.is_none()
            && committed_snapshot.is_some_and(|snapshot| {
                snapshot.displayed_page == document.current
                    && document.displayed_current == Some(document.current)
                    && !document.visible_commit_pending()
            });
        let display_pages = committed_snapshot
            .map(|snapshot| snapshot.pages.clone())
            .unwrap_or_default();
        let showing_committed_page = committed_snapshot
            .is_some_and(|snapshot| Some(snapshot.displayed_page) == document.displayed_current);
        PreparedViewerPages {
            target_error,
            target_ready,
            keep_previous_display: showing_committed_page && !target_ready,
            pending_placeholder_visible: self.pending_placeholder_visible,
            leading_cover_blank: committed_snapshot.map_or_else(
                || document.leading_cover_blank_spread_for(document.visible_current()),
                |snapshot| snapshot.leading_cover_blank,
            ),
            direction: committed_snapshot.map_or(document.direction, |snapshot| snapshot.direction),
            display_pages,
            viewport,
            retained_book_display: false,
        }
    }

    fn gpu_warmup_demand_key(&self) -> Option<GpuWarmupDemandKey> {
        let document = self.document.as_ref()?;
        document.displayed_current?;
        let visible_pages = document.visible_pages();
        let spad_promotion_pending = !self.pending_spad_promotions.is_empty();
        if visible_pages.is_empty()
            || (!spad_promotion_pending && document.has_visible_animation(&visible_pages))
            || document.has_pending_interactive_display()
            || self.viewport_transition_active()
        {
            return None;
        }
        let visible_end = visible_pages.iter().copied().max()?;
        if self
            .l1_frames
            .gpu_upload_failure_attempts
            .iter()
            .any(|(key, attempt)| {
                *attempt == 1
                    && key.open_generation == self.open_generation
                    && key.viewport == self.target_viewport
                    && (self.last_display_snapshot.as_ref().is_some_and(|snapshot| {
                        snapshot.pages.iter().any(|page| {
                            visible_pages.contains(&page.page)
                                && page
                                    .image
                                    .as_ref()
                                    .is_some_and(|image| image.id.0 == key.image_id)
                        })
                    }) || self
                        .l1_frames
                        .warmup_frames
                        .iter()
                        .any(|(frame_key, image)| {
                            frame_key.page > visible_end && image.id.0 == key.image_id
                        }))
            })
        {
            return None;
        }
        let mut fingerprint = std::collections::hash_map::DefaultHasher::new();
        for (key, image) in &self.l1_frames.warmup_frames {
            std::hash::Hash::hash(key, &mut fingerprint);
            std::hash::Hash::hash(&image.id.0, &mut fingerprint);
            std::hash::Hash::hash(&self.l1_frames.warmup_frame_cost.get(key), &mut fingerprint);
            std::hash::Hash::hash(
                &self.l1_frames.warmup_frame_revision.get(key),
                &mut fingerprint,
            );
        }
        for (key, image) in &self.l1_frames.history_frames {
            std::hash::Hash::hash(key, &mut fingerprint);
            std::hash::Hash::hash(&image.id.0, &mut fingerprint);
            std::hash::Hash::hash(
                &self.l1_frames.history_frame_cost.get(key),
                &mut fingerprint,
            );
            std::hash::Hash::hash(
                &self.l1_frames.history_frame_revision.get(key),
                &mut fingerprint,
            );
        }
        let l2_ready_revision = match document.l2_ready_revision() {
            Some(revision) => revision,
            None if spad_promotion_pending => 0,
            None => return None,
        };
        Some(GpuWarmupDemandKey {
            document_session_id: self.document_session_id,
            open_generation: self.open_generation,
            document_generation: document.generation,
            spad_promotion_revision: self.spad_promotion_revision,
            current_page: document.visible_current(),
            page_count: document.page_count,
            viewport: self.target_viewport,
            full_equivalent_viewport: self.full_equivalent_viewport,
            max_texture_side: self.max_texture_side,
            direction: document.direction,
            spread_setting_tag: warmup_spread_setting_tag(&document.spread_setting),
            cover_blank: document.cover_blank,
            quality: document.quality,
            visible_pages,
            l2_ready_revision,
            input_fingerprint: std::hash::Hasher::finish(&fingerprint),
        })
    }

    fn schedule_gpu_warmup_reconcile(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.gpu_warmup_demand_key() else {
            return;
        };
        if self.gpu_warmup_reconcile_scheduled.as_ref() == Some(&key)
            || self.gpu_warmup_reconcile_completed.as_ref() == Some(&key)
        {
            return;
        }
        self.gpu_warmup_reconcile_scheduled = Some(key.clone());
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            let _ = weak.update(cx, |this, cx| {
                if this.gpu_warmup_reconcile_scheduled.as_ref() != Some(&key) {
                    return;
                }
                this.gpu_warmup_reconcile_scheduled = None;
                if this.gpu_warmup_demand_key().as_ref() != Some(&key) {
                    this.schedule_gpu_warmup_reconcile(cx);
                    return;
                }
                let conversion_input = (
                    key.document_session_id,
                    key.document_generation,
                    key.viewport,
                    key.l2_ready_revision,
                    key.spad_promotion_revision,
                );
                if this.l1_frames.gpu_warmup_conversion_input != Some(conversion_input) {
                    this.l1_frames.gpu_warmup_conversion_input = Some(conversion_input);
                    if !this.l1_frames.gpu_warmup_conversion_failures.is_empty() {
                        this.gpu_warmup_failure_revision =
                            this.gpu_warmup_failure_revision.wrapping_add(1);
                    }
                    this.l1_frames.gpu_warmup_conversion_failures.clear();
                }
                let result = this.reconcile_gpu_warmup_frames(&key);
                match result {
                    Ok(GpuWarmupOutcome::Advanced | GpuWarmupOutcome::SpadPromotionAdvanced) => {
                        cx.notify();
                        this.schedule_gpu_warmup_reconcile(cx);
                    }
                    Ok(GpuWarmupOutcome::RejectedCandidate) => {
                        this.schedule_gpu_warmup_reconcile(cx);
                    }
                    Ok(GpuWarmupOutcome::Settled) => {
                        this.gpu_warmup_reconcile_completed = Some(key);
                    }
                    Err(L2ReadyUnavailable::Busy) => {
                        if let Some(document) = &this.document {
                            document.wake_after_l2_write();
                        }
                    }
                    // The manager wakes the Viewer after publishing the new revision.
                    Err(L2ReadyUnavailable::Changed) => {
                        this.schedule_gpu_warmup_reconcile(cx);
                    }
                    Err(L2ReadyUnavailable::Failed) => {
                        tracing::warn!("L1 Future could not read the selected L2 Ready input");
                    }
                }
            });
        })
        .detach();
    }

    fn refresh_gpu_warmup_input_cache(
        &mut self,
        demand: &GpuWarmupDemandKey,
    ) -> Result<(), L2ReadyUnavailable> {
        let document = self.document.as_ref().ok_or(L2ReadyUnavailable::Changed)?;
        let ready_key = GpuWarmupReadyInputKey {
            document_session_id: demand.document_session_id,
            open_generation: demand.open_generation,
            document_generation: demand.document_generation,
            l2_ready_revision: demand.l2_ready_revision,
            spad_promotion_revision: self.spad_promotion_revision,
        };
        let mut ready_snapshot_rebuilt = false;

        if self.gpu_warmup_input_cache.ready_key.as_ref() != Some(&ready_key) {
            let visible_end = demand
                .visible_pages
                .iter()
                .copied()
                .max()
                .ok_or(L2ReadyUnavailable::Changed)?;
            let mut ready_entries = Vec::new();
            for pending in &self.pending_spad_promotions {
                let promotion = &pending.promotion;
                if promotion.page <= visible_end
                    || pending.document_session_id != demand.document_session_id
                    || pending.open_generation != demand.open_generation
                {
                    continue;
                }
                let current =
                    document.is_spad_promotion_current(&promotion.target_path, promotion.page);
                if !current {
                    continue;
                }
                let suitable = promotion
                    .render_signature
                    .render_signature
                    .is_suitable_for(document.display_requirement(promotion.page));
                if !suitable {
                    continue;
                }
                let bytes = promotion
                    .frames
                    .iter()
                    .map(|frame| frame.image.pixels.len())
                    .fold(0usize, usize::saturating_add);
                ready_entries.push(
                    crate::domain::viewer_policy::gpu_warmup::BgraReadyEntrySnapshot {
                        key: promotion.render_signature,
                        page: promotion.page,
                        content_revision: promotion.content_revision,
                        bytes,
                        signature: promotion.render_signature.render_signature,
                    },
                );
            }
            if demand.l2_ready_revision != 0 || document.l2_ready_revision().is_some() {
                ready_entries.extend(document.l2_ready_snapshots(demand.l2_ready_revision)?);
            }
            self.gpu_warmup_input_cache.ready_entries = ready_entries;
            self.gpu_warmup_input_cache.ready_key = Some(ready_key.clone());
            self.gpu_warmup_input_cache.filtered_ready_key = None;
            self.gpu_warmup_input_cache.filtered_ready_entries.clear();
            self.gpu_warmup_input_cache.candidate_key = None;
            ready_snapshot_rebuilt = true;
        }

        let display_matches = self
            .gpu_warmup_input_cache
            .display_key
            .as_ref()
            .is_some_and(|key| key.matches_demand(demand));
        if !display_matches {
            let visible_end = demand
                .visible_pages
                .iter()
                .copied()
                .max()
                .ok_or(L2ReadyUnavailable::Changed)?;
            let desired_pages = document.desired_future_pages(&demand.visible_pages, visible_end);
            let mut desired_future_requirements = HashMap::new();
            for page in &desired_pages {
                desired_future_requirements.insert(*page, document.display_requirement(*page));
            }
            self.gpu_warmup_input_cache.desired_future_pages = desired_pages;
            self.gpu_warmup_input_cache.desired_future_requirements = desired_future_requirements;
            self.gpu_warmup_input_cache.display_key = Some(GpuWarmupDisplayInputKey {
                document_session_id: demand.document_session_id,
                open_generation: demand.open_generation,
                document_generation: demand.document_generation,
                current_page: demand.current_page,
                page_count: demand.page_count,
                viewport: demand.viewport,
                full_equivalent_viewport: demand.full_equivalent_viewport,
                max_texture_side: demand.max_texture_side,
                direction: demand.direction,
                spread_setting_tag: demand.spread_setting_tag,
                cover_blank: demand.cover_blank,
                quality: demand.quality,
                visible_pages: demand.visible_pages.clone(),
            });
            self.gpu_warmup_input_cache.candidate_key = None;
        }

        // A Ready snapshot can contain the same render key with new pixels
        // after that key was evicted from L2 and later reinserted. The planner
        // sees only texture keys and requirements, so retire a matching stale
        // L1 image before it can satisfy the candidate by key alone. This runs
        // only when the source snapshot changed, and compares the cached source
        // content revision without hashing pixels or tying L1 lifetime to L2
        // residency.
        if ready_snapshot_rebuilt {
            let replaced_l1_keys = self
                .gpu_warmup_input_cache
                .ready_entries
                .iter()
                .filter_map(|entry| {
                    let cached_revision = self
                        .l1_frames
                        .history_frame_revision
                        .get(&entry.key)
                        .or_else(|| self.l1_frames.warmup_frame_revision.get(&entry.key))
                        .or_else(|| {
                            self.l1_frames
                                .visible_oversize_frames
                                .get(&entry.key)
                                .map(|(revision, _)| revision)
                        })?;
                    (cached_revision.open_generation == demand.open_generation
                        && cached_revision.content_revision != entry.content_revision)
                        .then_some((entry.key, entry.content_revision))
                })
                .collect::<Vec<_>>();
            for (key, current_content_revision) in replaced_l1_keys {
                self.invalidate_l1_page_after_content_replacement(
                    key.page,
                    key,
                    current_content_revision,
                );
            }
        }

        let display_key = self
            .gpu_warmup_input_cache
            .display_key
            .as_ref()
            .expect("warmup display inputs were populated")
            .clone();
        let filtered_ready_key = (ready_key.clone(), self.gpu_warmup_failure_revision);
        if self.gpu_warmup_input_cache.filtered_ready_key.as_ref() != Some(&filtered_ready_key) {
            self.gpu_warmup_input_cache.filtered_ready_entries = self
                .gpu_warmup_input_cache
                .ready_entries
                .iter()
                .filter(|entry| {
                    if self
                        .l1_frames
                        .gpu_warmup_conversion_failures
                        .contains(&entry.key)
                    {
                        return false;
                    }
                    if self
                        .l1_frames
                        .gpu_warmup_upload_failures
                        .contains(&(entry.key, entry.content_revision))
                    {
                        return false;
                    }
                    true
                })
                .cloned()
                .collect();
            self.gpu_warmup_input_cache.filtered_ready_key = Some(filtered_ready_key);
        }
        let candidate_key = (ready_key, display_key, self.gpu_warmup_failure_revision);
        if self.gpu_warmup_input_cache.candidate_key.as_ref() != Some(&candidate_key) {
            let visible_end = demand
                .visible_pages
                .iter()
                .copied()
                .max()
                .unwrap_or_default();
            let candidates = {
                let cache = &self.gpu_warmup_input_cache;
                let mut candidates = Vec::new();
                for page in &cache.desired_future_pages {
                    let Some(requirement) = cache.desired_future_requirements.get(page).copied()
                    else {
                        continue;
                    };
                    if let Some(candidate) = resolve_future_candidate(
                        *page,
                        page.saturating_sub(visible_end),
                        requirement,
                        &cache.filtered_ready_entries,
                    ) {
                        candidates.push(candidate);
                    }
                }
                candidates
            };
            self.gpu_warmup_input_cache.ordered_candidates =
                order_gpu_warmup_candidates(&candidates);
            self.gpu_warmup_input_cache.candidate_key = Some(candidate_key);
        }

        Ok(())
    }

    fn reconcile_gpu_warmup_frames(
        &mut self,
        demand: &GpuWarmupDemandKey,
    ) -> Result<GpuWarmupOutcome, L2ReadyUnavailable> {
        let visible_pages = &demand.visible_pages;
        let Some(visible_end) = visible_pages.iter().copied().max() else {
            return Ok(GpuWarmupOutcome::Settled);
        };
        let Some(document) = self.document.as_ref() else {
            return Err(L2ReadyUnavailable::Changed);
        };
        let pending_spad_before = self.pending_spad_promotions.len();
        self.pending_spad_promotions.retain(|pending| {
            let promotion = &pending.promotion;
            promotion.page > visible_end
                && pending.document_session_id == demand.document_session_id
                && pending.open_generation == demand.open_generation
                && document.is_spad_promotion_current(&promotion.target_path, promotion.page)
                && promotion
                    .render_signature
                    .render_signature
                    .is_suitable_for(document.display_requirement(promotion.page))
        });
        if self.pending_spad_promotions.len() != pending_spad_before {
            self.spad_promotion_revision = self.spad_promotion_revision.wrapping_add(1);
            self.gpu_warmup_input_cache.ready_key = None;
            return Ok(GpuWarmupOutcome::Advanced);
        }
        self.refresh_gpu_warmup_input_cache(demand)?;
        let plan = {
            let cache = &self.gpu_warmup_input_cache;
            plan_gpu_warmup(
                visible_end,
                self.l1_frames.warmup_budget_bytes,
                &cache.ordered_candidates,
                &self.l1_frames.warmup_entry_snapshots,
                &self.l1_frames.history_entry_snapshots,
                &cache.desired_future_requirements,
            )
        };
        let upload = if let Some(candidate) = plan.upload_candidate {
            let spad_index = self.pending_spad_promotions.iter().position(|promotion| {
                promotion.promotion.page == candidate.page
                    && promotion.promotion.render_signature == candidate.bgra_key
                    && promotion.promotion.content_revision == candidate.content_revision
                    && promotion.promotion.page > visible_end
                    && promotion.document_session_id == demand.document_session_id
                    && promotion.open_generation == demand.open_generation
                    && self.document.as_ref().is_some_and(|document| {
                        document.is_spad_promotion_current(
                            &promotion.promotion.target_path,
                            promotion.promotion.page,
                        ) && promotion
                            .promotion
                            .render_signature
                            .render_signature
                            .is_suitable_for(document.display_requirement(promotion.promotion.page))
                    })
            });
            let (frames, from_spad) = if let Some(index) = spad_index {
                let pending = self
                    .pending_spad_promotions
                    .remove(index)
                    .expect("SPAD candidate index came from the pending queue");
                let promotion = pending.promotion;
                self.spad_promotion_revision = self.spad_promotion_revision.wrapping_add(1);
                self.gpu_warmup_input_cache.ready_key = None;
                (Arc::clone(&promotion.frames), true)
            } else {
                let document = self.document.as_ref().ok_or(L2ReadyUnavailable::Changed)?;
                (
                    document.l2_ready_frame(demand.l2_ready_revision, candidate.bgra_key)?,
                    false,
                )
            };
            match render_image_shared(frames, self.max_texture_side) {
                Ok(image) => Some((candidate, image, from_spad)),
                Err(error) => {
                    if self
                        .l1_frames
                        .gpu_warmup_conversion_failures
                        .insert(candidate.bgra_key)
                    {
                        self.gpu_warmup_failure_revision =
                            self.gpu_warmup_failure_revision.wrapping_add(1);
                    }
                    tracing::warn!(page = candidate.page, %error, "L1 Future image conversion failed");
                    return Ok(GpuWarmupOutcome::RejectedCandidate);
                }
            }
        } else {
            None
        };
        let pruned = !plan.stale_evict_candidates.is_empty();
        for eviction in &plan.stale_evict_candidates {
            self.remove_warmup_frame_key(eviction.key);
        }
        let Some((candidate, image, from_spad)) = upload else {
            return Ok(if pruned {
                GpuWarmupOutcome::Advanced
            } else {
                GpuWarmupOutcome::Settled
            });
        };
        for eviction in &plan.replacement_evict_candidates {
            self.remove_warmup_frame_key(eviction.key);
        }
        // Atlas upload happens later in the warmup paint path.
        self.insert_warmup_frame(
            image,
            L1FrameRevision {
                open_generation: demand.open_generation,
                content_revision: candidate.content_revision,
            },
            candidate.key,
        );
        if from_spad {
            Ok(GpuWarmupOutcome::SpadPromotionAdvanced)
        } else {
            Ok(GpuWarmupOutcome::Advanced)
        }
    }
}

#[path = "viewer_render.rs"]
mod render;

impl Drop for ViewerWindow {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        self.cache_overlay_task.take();
        if self.has_library_capabilities() {
            let _ = self.notify_reading_session();
        }
        if self.image_order_snapshot_applied {
            FolderImageReader::clear_viewer_order_override(&self.source);
        }
        if self.last_window_rect.is_some() || self.last_window_maximized.is_some() {
            SessionState::save_viewer_geometry(self.last_window_rect, self.last_window_maximized);
        }
    }
}

#[path = "viewer_ipc.rs"]
mod ipc;
#[path = "viewer_pages.rs"]
mod pages;

#[path = "viewer_render_canvas.rs"]
mod render_canvas;
#[path = "viewer_render_fullscreen.rs"]
mod render_fullscreen;
