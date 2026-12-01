use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui_kit::RenderImage;

use crate::domain::viewer_policy::working_set::{DisplayRequirement, PageRenderSignatureKey};

pub(super) const VIEWER_IMAGE_GENERATION_RAM_BUDGET_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ImageGenerationLane {
    Visible,
    Future,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImageGenerationState {
    Queued,
    Running,
    Cancelling,
    Completed,
}

pub(super) enum ImageGenerationRequestOutcome {
    Ready(Arc<RenderImage>),
    Pending,
    Failed(String),
    Stale,
}

/// Identifies the source image, independently from the navigation that needs it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ImageGenerationIdentity {
    pub(super) document_session_id: u64,
    pub(super) open_generation: u64,
    pub(super) document_generation: u64,
    pub(super) page: u32,
    pub(super) signature: Option<PageRenderSignatureKey>,
    pub(super) content_revision: Option<u64>,
    pub(super) page_revision: u64,
    pub(super) max_texture_side: u32,
    /// Exact geometry is part of identity when no keyed render signature exists.
    pub(super) unkeyed_requirement: Option<DisplayRequirement>,
    /// Used only when no stable render signature exists; this is an in-process token.
    pub(super) unkeyed_frame_source: Option<usize>,
}

impl ImageGenerationIdentity {
    pub(super) fn for_page(
        (document_session_id, open_generation, document_generation): (u64, u64, u64),
        page: u32,
        signature: Option<PageRenderSignatureKey>,
        content_revision: Option<u64>,
        page_revision: u64,
        max_texture_side: u32,
    ) -> Self {
        Self {
            document_session_id,
            open_generation,
            document_generation,
            page,
            signature,
            content_revision,
            page_revision,
            max_texture_side,
            unkeyed_requirement: None,
            unkeyed_frame_source: None,
        }
    }
}

pub(super) struct ImageGenerationRequest {
    pub(super) id: u64,
    pub(super) identity: ImageGenerationIdentity,
    pub(super) lane: ImageGenerationLane,
    pub(super) state: ImageGenerationState,
    pub(super) source: &'static str,
    pub(super) requirement: DisplayRequirement,
    pub(super) reserved_bytes: usize,
    /// Request-scoped retry correlation only; never participates in image validity.
    pub(super) nav_id: u64,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) visible_interest: bool,
    pub(super) completed_image: Option<Arc<RenderImage>>,
}

pub(super) struct ImageGenerationRequestSpec {
    pub(super) identity: ImageGenerationIdentity,
    pub(super) lane: ImageGenerationLane,
    pub(super) source: &'static str,
    pub(super) requirement: DisplayRequirement,
    pub(super) input_bytes: usize,
    pub(super) nav_id: u64,
}

#[derive(Default)]
pub(super) struct ImageGenerationCoordinator {
    next_request_id: u64,
    requests: HashMap<u64, ImageGenerationRequest>,
    visible_slot: Option<u64>,
    future_slot: Option<u64>,
    queued_visible: Option<u64>,
    queued_future: Option<u64>,
    reserved_bytes: usize,
    failed: VecDeque<(ImageGenerationIdentity, u64, &'static str, String)>,
}

impl ImageGenerationCoordinator {
    pub(super) fn allocate_id(&mut self) -> u64 {
        loop {
            self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
            if !self.requests.contains_key(&self.next_request_id) {
                return self.next_request_id;
            }
        }
    }

    pub(super) fn clear_failures(&mut self) {
        self.failed.clear();
    }

    pub(super) fn failed_reason(
        &self,
        identity: &ImageGenerationIdentity,
        nav_id: u64,
        source: &'static str,
    ) -> Option<&str> {
        self.failed
            .iter()
            .find(|(failed, failed_nav_id, failed_source, _)| {
                failed == identity && *failed_nav_id == nav_id && *failed_source == source
            })
            .map(|(_, _, _, reason)| reason.as_str())
    }

    pub(super) fn remember_failure(
        &mut self,
        identity: ImageGenerationIdentity,
        nav_id: u64,
        source: &'static str,
        reason: String,
    ) {
        self.failed
            .retain(|(failed, failed_nav_id, failed_source, _)| {
                failed != &identity || *failed_nav_id != nav_id || *failed_source != source
            });
        self.failed.push_back((identity, nav_id, source, reason));
        while self.failed.len() > 64 {
            self.failed.pop_front();
        }
    }

    pub(super) fn find_matching(&self, identity: &ImageGenerationIdentity) -> Option<u64> {
        self.requests
            .values()
            .find(|request| &request.identity == identity)
            .map(|request| request.id)
    }

    pub(super) fn request(&self, id: u64) -> Option<&ImageGenerationRequest> {
        self.requests.get(&id)
    }

    pub(super) fn update_queued_source(
        &mut self,
        id: u64,
        source: &'static str,
        requirement: DisplayRequirement,
        input_bytes: usize,
        nav_id: u64,
    ) {
        let Some(request) = self.requests.get_mut(&id) else {
            return;
        };
        if request.state != ImageGenerationState::Queued {
            return;
        }
        request.source = source;
        request.requirement = requirement;
        request.reserved_bytes = input_bytes.saturating_mul(2);
        request.nav_id = nav_id;
    }

    pub(super) fn request_ids(&self) -> Vec<u64> {
        self.requests.keys().copied().collect()
    }

    pub(super) fn running_id(&self, lane: ImageGenerationLane) -> Option<u64> {
        match lane {
            ImageGenerationLane::Visible => self.visible_slot,
            ImageGenerationLane::Future => self.future_slot,
        }
    }

    pub(super) fn completed_id(&self, lane: ImageGenerationLane) -> Option<u64> {
        self.running_id(lane).filter(|id| {
            self.requests
                .get(id)
                .is_some_and(|request| request.state == ImageGenerationState::Completed)
        })
    }

    pub(super) fn queue(&mut self, id: u64, spec: ImageGenerationRequestSpec) {
        let ImageGenerationRequestSpec {
            identity,
            lane,
            source,
            requirement,
            input_bytes,
            nav_id,
        } = spec;
        let replaced_id = match lane {
            ImageGenerationLane::Visible => self.queued_visible.replace(id),
            ImageGenerationLane::Future => self.queued_future.replace(id),
        };
        let replaced = replaced_id
            .filter(|replaced_id| *replaced_id != id)
            .and_then(|replaced_id| self.remove(replaced_id));
        self.requests.insert(
            id,
            ImageGenerationRequest {
                id,
                identity,
                lane,
                state: ImageGenerationState::Queued,
                source,
                requirement,
                reserved_bytes: input_bytes.saturating_mul(2),
                nav_id,
                cancel: Arc::new(AtomicBool::new(false)),
                visible_interest: lane == ImageGenerationLane::Visible,
                completed_image: None,
            },
        );
        drop(replaced);
    }

    pub(super) fn promote_queued_to_visible(&mut self, id: u64) {
        let Some(request) = self.requests.get(&id) else {
            return;
        };
        if request.state != ImageGenerationState::Queued
            || request.lane != ImageGenerationLane::Future
        {
            return;
        }
        if self.queued_future == Some(id) {
            self.queued_future = None;
        }
        let replaced_id = self.queued_visible.replace(id);
        let replaced = replaced_id
            .filter(|replaced_id| *replaced_id != id)
            .and_then(|replaced_id| self.remove(replaced_id));
        if let Some(request) = self.requests.get_mut(&id) {
            request.lane = ImageGenerationLane::Visible;
            request.visible_interest = true;
        }
        drop(replaced);
    }

    fn reservation_fits_with(request: &ImageGenerationRequest, reserved_bytes: usize) -> bool {
        let exclusive_limit = usize::try_from(request.identity.max_texture_side)
            .unwrap_or(usize::MAX)
            .saturating_pow(2)
            .saturating_mul(8);
        reserved_bytes.saturating_add(request.reserved_bytes)
            <= VIEWER_IMAGE_GENERATION_RAM_BUDGET_BYTES
            || (reserved_bytes == 0 && request.reserved_bytes <= exclusive_limit)
    }

    fn start_slot_available(&self, request: &ImageGenerationRequest) -> bool {
        request.state == ImageGenerationState::Queued
            && self.running_id(request.lane).is_none()
            && !(request.lane == ImageGenerationLane::Future && self.queued_visible.is_some())
    }

    pub(super) fn completed_future_blocking_visible(&self, id: u64) -> Option<u64> {
        let visible = self.requests.get(&id)?;
        if visible.lane != ImageGenerationLane::Visible
            || !self.start_slot_available(visible)
            || Self::reservation_fits_with(visible, self.reserved_bytes)
        {
            return None;
        }
        let future_id = self.completed_id(ImageGenerationLane::Future)?;
        let future = self.requests.get(&future_id)?;
        let remaining_bytes = self.reserved_bytes.saturating_sub(future.reserved_bytes);
        (future.identity != visible.identity
            && Self::reservation_fits_with(visible, remaining_bytes))
        .then_some(future_id)
    }

    pub(super) fn can_start(&self, id: u64) -> bool {
        self.requests.get(&id).is_some_and(|request| {
            self.start_slot_available(request)
                && Self::reservation_fits_with(request, self.reserved_bytes)
        })
    }

    pub(super) fn start(&mut self, id: u64) -> Option<Arc<AtomicBool>> {
        if !self.can_start(id) {
            return None;
        }
        let request = self.requests.get_mut(&id)?;
        request.state = ImageGenerationState::Running;
        match request.lane {
            ImageGenerationLane::Visible => {
                self.visible_slot = Some(id);
                self.queued_visible = None;
            }
            ImageGenerationLane::Future => {
                self.future_slot = Some(id);
                self.queued_future = None;
            }
        }
        self.reserved_bytes = self.reserved_bytes.saturating_add(request.reserved_bytes);
        Some(Arc::clone(&request.cancel))
    }

    pub(super) fn promote_running_to_visible(&mut self, id: u64) {
        let Some(request) = self.requests.get(&id) else {
            return;
        };
        if request.state != ImageGenerationState::Running
            || request.lane != ImageGenerationLane::Future
            || self.visible_slot.is_some()
        {
            return;
        }
        if self.future_slot == Some(id) {
            self.future_slot = None;
        }
        self.visible_slot = Some(id);
        if let Some(request) = self.requests.get_mut(&id) {
            request.lane = ImageGenerationLane::Visible;
            request.visible_interest = true;
        }
    }

    pub(super) fn request_visible_interest(&mut self, id: u64) {
        if let Some(request) = self.requests.get_mut(&id) {
            request.visible_interest = true;
        }
    }

    pub(super) fn request_cancel(&mut self, id: u64) {
        let Some(request) = self.requests.get_mut(&id) else {
            return;
        };
        if !matches!(request.state, ImageGenerationState::Running) {
            return;
        }
        request.state = ImageGenerationState::Cancelling;
        request.cancel.store(true, Ordering::Release);
    }

    pub(super) fn mark_completed(&mut self, id: u64, image: Arc<RenderImage>) -> bool {
        let Some(request) = self.requests.get_mut(&id) else {
            return false;
        };
        if !matches!(request.state, ImageGenerationState::Running) {
            return false;
        }
        request.state = ImageGenerationState::Completed;
        request.completed_image = Some(image);
        true
    }

    pub(super) fn take_completed(&mut self, id: u64) -> Option<ImageGenerationRequest> {
        if self
            .requests
            .get(&id)
            .is_none_or(|request| request.state != ImageGenerationState::Completed)
        {
            return None;
        }
        self.remove(id)
    }

    pub(super) fn remove(&mut self, id: u64) -> Option<ImageGenerationRequest> {
        let request = self.requests.remove(&id)?;
        if self.visible_slot == Some(id) {
            self.visible_slot = None;
        }
        if self.future_slot == Some(id) {
            self.future_slot = None;
        }
        if self.queued_visible == Some(id) {
            self.queued_visible = None;
        }
        if self.queued_future == Some(id) {
            self.queued_future = None;
        }
        if matches!(
            request.state,
            ImageGenerationState::Running
                | ImageGenerationState::Cancelling
                | ImageGenerationState::Completed
        ) {
            self.reserved_bytes = self.reserved_bytes.saturating_sub(request.reserved_bytes);
        }
        Some(request)
    }

    pub(super) fn reserved_bytes(&self) -> usize {
        self.reserved_bytes
    }

    pub(super) fn cancel_all(&mut self) {
        for request in self.requests.values() {
            request.cancel.store(true, Ordering::Release);
        }
        self.requests.clear();
        self.visible_slot = None;
        self.future_slot = None;
        self.queued_visible = None;
        self.queued_future = None;
        self.reserved_bytes = 0;
    }
}
