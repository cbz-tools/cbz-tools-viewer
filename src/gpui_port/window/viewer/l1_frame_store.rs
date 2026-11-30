//! Coordinator-owned L1 texture/frame state.
//!
//! The store groups Future/History residency, revision/cost accounting,
//! upload failures, paint success, and deferred GPU image drops. It is not a
//! GPUI Entity and is only accessed by the Viewer coordinator.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui_kit::RenderImage;
use lru::LruCache;

use crate::domain::viewer_policy::working_set::{GpuTextureEntrySnapshot, PageRenderSignatureKey};

use super::{AnimationVisibleFrameKey, GpuUploadFailureKey, L1FrameRevision, UnkeyedVisibleFrame};

type GpuWarmupConversionInput = (u64, u64, (u32, u32), u64, u64);

pub(super) struct L1FrameStore {
    pub(super) history_frames: LruCache<PageRenderSignatureKey, Arc<RenderImage>>,
    pub(super) warmup_frames: LruCache<PageRenderSignatureKey, Arc<RenderImage>>,
    pub(super) history_entry_snapshots: Vec<GpuTextureEntrySnapshot>,
    pub(super) warmup_entry_snapshots: Vec<GpuTextureEntrySnapshot>,
    pub(super) painted_warmup_image_ids: HashSet<usize>,
    pub(super) visible_oversize_frames:
        HashMap<PageRenderSignatureKey, (L1FrameRevision, Arc<RenderImage>)>,
    pub(super) unkeyed_visible_frames: HashMap<u32, UnkeyedVisibleFrame>,
    pub(super) animation_visible_frames: HashMap<u32, (AnimationVisibleFrameKey, Arc<RenderImage>)>,
    pub(super) pending_frame_drops: Vec<Arc<RenderImage>>,
    pub(super) history_frame_cost: HashMap<PageRenderSignatureKey, usize>,
    pub(super) history_frame_revision: HashMap<PageRenderSignatureKey, L1FrameRevision>,
    pub(super) history_frame_bytes: usize,
    pub(super) warmup_frame_cost: HashMap<PageRenderSignatureKey, usize>,
    pub(super) warmup_frame_revision: HashMap<PageRenderSignatureKey, L1FrameRevision>,
    pub(super) warmup_frame_bytes: usize,
    pub(super) history_budget_bytes: usize,
    pub(super) warmup_budget_bytes: usize,
    pub(super) gpu_upload_failure_attempts: HashMap<GpuUploadFailureKey, u8>,
    pub(super) gpu_upload_terminal_errors: HashMap<GpuUploadFailureKey, String>,
    pub(super) gpu_warmup_conversion_failures: HashSet<PageRenderSignatureKey>,
    pub(super) gpu_warmup_conversion_input: Option<GpuWarmupConversionInput>,
    pub(super) gpu_warmup_upload_failures: HashSet<(PageRenderSignatureKey, u64)>,
}

impl L1FrameStore {
    pub(super) fn new(warmup_budget_bytes: usize, history_budget_bytes: usize) -> Self {
        Self {
            history_frames: LruCache::unbounded(),
            warmup_frames: LruCache::unbounded(),
            history_entry_snapshots: Vec::new(),
            warmup_entry_snapshots: Vec::new(),
            painted_warmup_image_ids: HashSet::new(),
            visible_oversize_frames: HashMap::new(),
            unkeyed_visible_frames: HashMap::new(),
            animation_visible_frames: HashMap::new(),
            pending_frame_drops: Vec::new(),
            history_frame_cost: HashMap::new(),
            history_frame_revision: HashMap::new(),
            history_frame_bytes: 0,
            warmup_frame_cost: HashMap::new(),
            warmup_frame_revision: HashMap::new(),
            warmup_frame_bytes: 0,
            history_budget_bytes,
            warmup_budget_bytes,
            gpu_upload_failure_attempts: HashMap::new(),
            gpu_upload_terminal_errors: HashMap::new(),
            gpu_warmup_conversion_failures: HashSet::new(),
            gpu_warmup_conversion_input: None,
            gpu_warmup_upload_failures: HashSet::new(),
        }
    }
}
