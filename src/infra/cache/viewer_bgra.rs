use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use xxhash_rust::xxh3::Xxh3Default;

use crate::{
    domain::{
        app_settings::ViewerQuality,
        viewer_policy::{
            gpu_warmup::BgraReadyEntrySnapshot,
            working_set::{
                DisplayRequirement, PageRenderSignatureKey, RenderSignature,
                page_render_signature_rank,
            },
        },
    },
    infra::image::decode::FrameData,
};

pub(crate) type BgraCacheKey = PageRenderSignatureKey;
// ── BGRA ページキャッシュ ────────────────────────────────────────────────────

struct CachedBgraPage {
    frames: Arc<Vec<FrameData>>,
    bytes: usize,
    source: &'static str,
    content_fingerprint: Option<u128>,
    content_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BgraContentIdentity {
    pub fingerprint: Option<u128>,
    pub revision: u64,
}

static NEXT_CONTENT_REVISION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BgraEvictionOutcome {
    pub evicted_count: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BgraInsertOutcome {
    pub inserted: bool,
    pub inserted_survived: bool,
    pub eviction: BgraEvictionOutcome,
}

/// BG と interactive の責務境界を越えない BGRA 専用 LRU。
/// 保持・参照・挿入・退避だけに閉じ、優先順位や dispatch 判断は持たない。
pub(crate) struct BgraPageCache {
    entries: HashMap<BgraCacheKey, CachedBgraPage>,
    order: VecDeque<BgraCacheKey>,
    current_bytes: usize,
    max_bytes: usize,
    mutation_revision: u64,
}

pub(crate) fn frames_content_fingerprint(frames: &[FrameData]) -> u128 {
    let mut hasher = Xxh3Default::new();
    hasher.update(b"cbz-viewer-bgra-content-v1");
    hasher.update(&(frames.len() as u64).to_le_bytes());
    for frame in frames {
        hasher.update(&frame.image.width.to_le_bytes());
        hasher.update(&frame.image.height.to_le_bytes());
        hasher.update(&frame.delay_ms.to_le_bytes());
        let pixels = frame.image.pixels.as_slice();
        hasher.update(&(pixels.len() as u64).to_le_bytes());
        hasher.update(pixels);
    }
    hasher.digest128()
}

pub(crate) fn next_content_revision() -> u64 {
    NEXT_CONTENT_REVISION.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn frames_content_identity(frames: &[FrameData]) -> BgraContentIdentity {
    BgraContentIdentity {
        fingerprint: Some(frames_content_fingerprint(frames)),
        revision: next_content_revision(),
    }
}

impl BgraPageCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            current_bytes: 0,
            max_bytes: 0,
            mutation_revision: 0,
        }
    }

    pub(crate) fn set_max_bytes_with_context(
        &mut self,
        max_bytes: usize,
        current_page: u32,
        protected_pages: &HashSet<u32>,
    ) -> BgraEvictionOutcome {
        self.max_bytes = max_bytes;
        self.evict_to_budget("budget_update", current_page, protected_pages)
    }

    pub(crate) fn get(&mut self, key: &BgraCacheKey) -> Option<Arc<Vec<FrameData>>> {
        let frames = self
            .entries
            .get(key)
            .map(|entry| Arc::clone(&entry.frames))?;
        self.order.retain(|k| k != key);
        self.order.push_back(*key);
        Some(frames)
    }

    /// Planner が選んだ exact L2 entry を非破壊参照する。
    /// LRU を touch せず、remove せず、統計も変えない。
    /// Executor が候補を再選択しないための参照 API。
    pub(crate) fn peek_exact(
        &self,
        key: &BgraCacheKey,
    ) -> Option<(Arc<Vec<FrameData>>, RenderSignature)> {
        let entry = self.entries.get(key)?;
        Some((Arc::clone(&entry.frames), key.render_signature))
    }

    pub(crate) fn best_suitable_candidate(
        &self,
        page: u32,
        requirement: DisplayRequirement,
    ) -> Option<BgraCacheKey> {
        let mut best: Option<((u64, u32, u32, usize), BgraCacheKey)> = None;
        for (candidate, entry) in &self.entries {
            let Some(rank) = page_render_signature_rank(
                candidate.page,
                candidate.render_signature,
                page,
                requirement,
                entry.bytes,
            ) else {
                continue;
            };
            if best.as_ref().is_none_or(|(prev, _)| rank < *prev) {
                best = Some((rank, *candidate));
            }
        }
        best.map(|(_, key)| key)
    }

    pub(crate) fn get_suitable_with_identity(
        &mut self,
        page: u32,
        requirement: DisplayRequirement,
    ) -> Option<(Arc<Vec<FrameData>>, RenderSignature, BgraContentIdentity)> {
        let key = self.best_suitable_candidate(page, requirement)?;
        let entry = self.entries.get(&key)?;
        let frames = Arc::clone(&entry.frames);
        let identity = BgraContentIdentity {
            fingerprint: entry.content_fingerprint,
            revision: entry.content_revision,
        };
        self.order.retain(|cached_key| cached_key != &key);
        self.order.push_back(key);
        Some((frames, key.render_signature, identity))
    }

    pub(crate) fn contains(&self, key: &BgraCacheKey) -> bool {
        self.entries.contains_key(key)
    }

    pub(crate) fn contains_page(&self, page: u32) -> bool {
        self.entries.keys().any(|key| key.page == page)
    }

    pub(crate) fn ready_entry_snapshots(&self) -> Vec<BgraReadyEntrySnapshot> {
        self.entries
            .iter()
            .map(|(key, entry)| BgraReadyEntrySnapshot {
                key: *key,
                page: key.page,
                content_revision: entry.content_revision,
                bytes: entry.bytes,
                signature: key.render_signature,
            })
            .collect()
    }

    pub(crate) fn page_order(&self) -> Vec<u32> {
        let mut pages = Vec::new();
        let mut seen = HashSet::new();
        for key in &self.order {
            if seen.insert(key.page) {
                pages.push(key.page);
            }
        }
        pages
    }

    pub(crate) fn remove_page(&mut self, page: u32) -> BgraEvictionOutcome {
        let mut evicted_count: usize = 0;
        let mut removed_any = false;
        let keys: Vec<BgraCacheKey> = self
            .entries
            .keys()
            .filter(|key| key.page == page)
            .cloned()
            .collect();
        for key in keys {
            if let Some(old) = self.entries.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(old.bytes);
                self.order.retain(|k| k != &key);
                evicted_count = evicted_count.saturating_add(1);
                removed_any = true;
            }
        }
        if removed_any {
            self.bump_mutation_revision();
        }
        BgraEvictionOutcome { evicted_count }
    }

    /// Removes cached entries generated with a different quality setting.
    /// This is a render-condition invalidation, not an LRU eviction.
    pub(crate) fn retain_quality(&mut self, quality: ViewerQuality) -> usize {
        let previous_entry_count = self.entries.len();
        let mut removed_bytes = 0usize;
        self.entries.retain(|key, entry| {
            if key.render_signature.quality == quality {
                true
            } else {
                removed_bytes = removed_bytes.saturating_add(entry.bytes);
                false
            }
        });
        let removed_count = previous_entry_count.saturating_sub(self.entries.len());
        if removed_count > 0 {
            let entries = &self.entries;
            self.order.retain(|key| entries.contains_key(key));
            self.current_bytes = self.current_bytes.saturating_sub(removed_bytes);
            self.bump_mutation_revision();
        }
        removed_count
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_with_context(
        &mut self,
        key: BgraCacheKey,
        frames: Arc<Vec<FrameData>>,
        source: &'static str,
        content_identity: BgraContentIdentity,
        current_page: u32,
        protected_pages: &HashSet<u32>,
    ) -> BgraInsertOutcome {
        let Some(bytes) = Self::static_bgra_bytes(frames.as_ref()) else {
            return BgraInsertOutcome::default();
        };
        if self.max_bytes == 0 || bytes > self.max_bytes {
            return BgraInsertOutcome::default();
        }
        if let Some(old) = self.entries.get(&key) {
            let same_owner = Arc::ptr_eq(&old.frames, &frames);
            let same_fingerprint = old.content_fingerprint.is_some()
                && old.content_fingerprint == content_identity.fingerprint;
            if same_owner || same_fingerprint {
                self.order.retain(|cached_key| cached_key != &key);
                self.order.push_back(key);
                return BgraInsertOutcome {
                    inserted: true,
                    inserted_survived: true,
                    eviction: BgraEvictionOutcome::default(),
                };
            }
        }
        let inserted_key = key;
        if let Some(old) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(old.bytes);
            self.order.retain(|k| k != &key);
        }
        self.current_bytes = self.current_bytes.saturating_add(bytes);
        self.order.push_back(key);
        self.entries.insert(
            key,
            CachedBgraPage {
                frames,
                bytes,
                source,
                content_fingerprint: content_identity.fingerprint,
                content_revision: content_identity.revision,
            },
        );
        self.bump_mutation_revision();
        let eviction = self.evict_to_budget("insert", current_page, protected_pages);
        let inserted_survived = self.entries.contains_key(&inserted_key);
        BgraInsertOutcome {
            inserted: true,
            inserted_survived,
            eviction,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_with_eviction_candidates(
        &mut self,
        key: BgraCacheKey,
        frames: Arc<Vec<FrameData>>,
        source: &'static str,
        content_identity: BgraContentIdentity,
        eviction_candidates: &[u32],
        protected_pages: &HashSet<u32>,
    ) -> BgraInsertOutcome {
        // 退避候補の順位付けは planner 側の責務なので、この層では候補順をそのまま使う。
        // 候補だけでは budget を満たせない場合、挿入済みページでも残せないことがある。
        let Some(bytes) = Self::static_bgra_bytes(frames.as_ref()) else {
            return BgraInsertOutcome::default();
        };
        if self.max_bytes == 0 || bytes > self.max_bytes {
            return BgraInsertOutcome::default();
        }

        if let Some(old) = self.entries.get(&key) {
            let same_owner = Arc::ptr_eq(&old.frames, &frames);
            let same_fingerprint = old.content_fingerprint.is_some()
                && old.content_fingerprint == content_identity.fingerprint;
            if same_owner || same_fingerprint {
                self.order.retain(|cached_key| cached_key != &key);
                self.order.push_back(key);
                return BgraInsertOutcome {
                    inserted: true,
                    inserted_survived: true,
                    eviction: BgraEvictionOutcome::default(),
                };
            }
        }

        let inserted_key = key;
        if let Some(old) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(old.bytes);
            self.order.retain(|k| k != &key);
        }
        self.current_bytes = self.current_bytes.saturating_add(bytes);
        self.order.push_back(key);
        self.entries.insert(
            key,
            CachedBgraPage {
                frames,
                bytes,
                source,
                content_fingerprint: content_identity.fingerprint,
                content_revision: content_identity.revision,
            },
        );
        self.bump_mutation_revision();

        let mut eviction = BgraEvictionOutcome::default();
        let mut inserted_survived = true;
        while self.current_bytes > self.max_bytes {
            let next_page = eviction_candidates.iter().copied().find(|page| {
                *page != inserted_key.page
                    && !protected_pages.contains(page)
                    && self.contains_page(*page)
            });
            let Some(page) = next_page else {
                break;
            };
            let outcome = self.remove_page(page);
            eviction.evicted_count = eviction.evicted_count.saturating_add(outcome.evicted_count);
        }

        if self.current_bytes > self.max_bytes && self.contains_page(inserted_key.page) {
            let outcome = self.remove_page(inserted_key.page);
            eviction.evicted_count = eviction.evicted_count.saturating_add(outcome.evicted_count);
            inserted_survived = false;
        }

        BgraInsertOutcome {
            inserted: true,
            inserted_survived: inserted_survived && self.entries.contains_key(&inserted_key),
            eviction,
        }
    }

    pub(crate) fn static_bgra_bytes(frames: &[FrameData]) -> Option<usize> {
        if frames.len() != 1 {
            return None;
        }
        Some(frames[0].image.pixels.len())
    }

    fn evict_to_budget(
        &mut self,
        trigger: &'static str,
        current_page: u32,
        protected_pages: &HashSet<u32>,
    ) -> BgraEvictionOutcome {
        let mut evicted_count: usize = 0;
        while self.current_bytes > self.max_bytes {
            let next_index = self
                .order
                .iter()
                .position(|key| !protected_pages.contains(&key.page));
            let key = match next_index {
                Some(index) => self
                    .order
                    .remove(index)
                    .expect("position came from the same deque"),
                None => match self.order.pop_front() {
                    Some(key) => key,
                    None => {
                        self.current_bytes = 0;
                        break;
                    }
                },
            };
            let outside_protected_set = !protected_pages.contains(&key.page);
            if let Some(old) = self.entries.remove(&key) {
                let cache_bytes_before = self.current_bytes;
                let distance = key.page.abs_diff(current_page);
                tracing::debug!(
                    "[bg_bgra.evict] page={} target={}x{} quality={:?} bytes={} reason=budget source={} trigger={} bg_bgra.current_bytes_before={} bg_bgra.current_bytes_after={} bg_bgra.max_bytes={} current_page={} distance={} outside_protected_set={}",
                    key.page,
                    key.render_signature.target_w,
                    key.render_signature.target_h,
                    key.render_signature.quality,
                    old.bytes,
                    old.source,
                    trigger,
                    cache_bytes_before,
                    cache_bytes_before.saturating_sub(old.bytes),
                    self.max_bytes,
                    current_page,
                    distance,
                    outside_protected_set
                );
                self.current_bytes = self.current_bytes.saturating_sub(old.bytes);
                evicted_count = evicted_count.saturating_add(1);
            }
        }
        if evicted_count > 0 {
            self.bump_mutation_revision();
        }
        BgraEvictionOutcome { evicted_count }
    }

    fn bump_mutation_revision(&mut self) {
        self.mutation_revision = self.mutation_revision.saturating_add(1);
    }

    pub(crate) fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    pub(crate) fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub(crate) fn mutation_revision(&self) -> u64 {
        self.mutation_revision
    }

    pub(crate) fn content_revision(&self, key: &BgraCacheKey) -> Option<u64> {
        self.entries.get(key).map(|entry| entry.content_revision)
    }

    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
    }
}
