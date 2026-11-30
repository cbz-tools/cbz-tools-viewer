//! L2 BGRA8 と移動先 Document に引き継いだ SPAD Ready を供給元とする、future 専用 GPU L1 の計画器。
//! 毎 frame 理想集合へ完全同期せず、空きがある間は追加し、
//! 満杯時は現在保持中の worst rank より近い candidate だけを順位改善として置換する。
//! 過去 page は History の責務。

use std::collections::HashMap;

use super::streaming_cache::SimpleStreamingCachePolicy;
use super::working_set::{
    DisplayRequirement, GpuTextureEntrySnapshot, PageRenderSignatureKey, RenderSignature,
    page_render_signature_rank,
};

pub(crate) fn desired_gpu_warmup_sequence(
    current_page: u32,
    page_count: u32,
    visible_pages: Vec<u32>,
) -> Vec<u32> {
    SimpleStreamingCachePolicy::new(current_page, page_count, visible_pages).desired_sequence()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BgraReadyEntrySnapshot {
    pub(crate) key: PageRenderSignatureKey,
    pub(crate) page: u32,
    pub(crate) content_revision: u64,
    pub(crate) bytes: usize,
    pub(crate) signature: RenderSignature,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GpuWarmupCandidateSnapshot {
    pub(crate) bgra_key: PageRenderSignatureKey,
    pub(crate) key: PageRenderSignatureKey,
    pub(crate) page: u32,
    pub(crate) content_revision: u64,
    pub(crate) bytes: usize,
    pub(crate) distance: u32,
    pub(crate) requirement: DisplayRequirement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GpuWarmupEvictCandidate {
    pub(crate) key: PageRenderSignatureKey,
    pub(crate) page: u32,
    pub(crate) bytes: usize,
    pub(crate) reason: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GpuWarmupUploadCandidate {
    pub(crate) bgra_key: PageRenderSignatureKey,
    pub(crate) key: PageRenderSignatureKey,
    pub(crate) page: u32,
    pub(crate) content_revision: u64,
    pub(crate) bytes: usize,
    pub(crate) distance: u32,
    pub(crate) requirement: DisplayRequirement,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GpuWarmupPlan {
    pub(crate) stale_evict_candidates: Vec<GpuWarmupEvictCandidate>,
    pub(crate) replacement_evict_candidates: Vec<GpuWarmupEvictCandidate>,
    pub(crate) upload_candidate: Option<GpuWarmupUploadCandidate>,
}

pub(crate) fn best_ready_candidate(
    page: u32,
    requirement: DisplayRequirement,
    ready_entries: &[BgraReadyEntrySnapshot],
) -> Option<BgraReadyEntrySnapshot> {
    let mut best: Option<((u64, u32, u32, usize), BgraReadyEntrySnapshot)> = None;
    for candidate in ready_entries {
        let Some(rank) = page_render_signature_rank(
            candidate.page,
            candidate.signature,
            page,
            requirement,
            candidate.bytes,
        ) else {
            continue;
        };
        if best.as_ref().is_none_or(|(prev, _)| rank < *prev) {
            best = Some((rank, candidate.clone()));
        }
    }
    best.map(|(_, candidate)| candidate)
}

pub(crate) fn resolve_future_candidate(
    page: u32,
    distance: u32,
    requirement: DisplayRequirement,
    ready_entries: &[BgraReadyEntrySnapshot],
) -> Option<GpuWarmupCandidateSnapshot> {
    let ready = best_ready_candidate(page, requirement, ready_entries)?;
    Some(GpuWarmupCandidateSnapshot {
        bgra_key: ready.key,
        key: PageRenderSignatureKey {
            page,
            render_signature: ready.signature,
        },
        page,
        content_revision: ready.content_revision,
        bytes: ready.bytes,
        distance,
        requirement,
    })
}

fn entry_satisfies_requirement(
    entry: &GpuTextureEntrySnapshot,
    page: u32,
    requirement: DisplayRequirement,
) -> bool {
    page_render_signature_rank(
        entry.page,
        entry.key.render_signature,
        page,
        requirement,
        entry.bytes,
    )
    .is_some()
}

fn candidate_is_satisfied(
    candidate: &GpuWarmupCandidateSnapshot,
    warm_entries: &[GpuTextureEntrySnapshot],
    history_entries: &[GpuTextureEntrySnapshot],
) -> bool {
    warm_entries
        .iter()
        .any(|entry| entry_satisfies_requirement(entry, candidate.page, candidate.requirement))
        || history_entries
            .iter()
            .any(|entry| entry_satisfies_requirement(entry, candidate.page, candidate.requirement))
}

pub(crate) fn plan_gpu_warmup(
    visible_end: u32,
    warm_capacity_bytes: usize,
    ordered_candidates: &[GpuWarmupCandidateSnapshot],
    current_warm_entries: &[GpuTextureEntrySnapshot],
    history_entries: &[GpuTextureEntrySnapshot],
    desired_future_requirements: &HashMap<u32, DisplayRequirement>,
) -> GpuWarmupPlan {
    let mut stale_evict_candidates = Vec::new();
    let mut retained_warm_entries = Vec::new();
    for entry in current_warm_entries {
        if entry.page <= visible_end {
            stale_evict_candidates.push(GpuWarmupEvictCandidate {
                key: entry.key,
                page: entry.page,
                bytes: entry.bytes,
                reason: "past",
            });
            continue;
        }

        let Some(requirement) = desired_future_requirements.get(&entry.page).copied() else {
            stale_evict_candidates.push(GpuWarmupEvictCandidate {
                key: entry.key,
                page: entry.page,
                bytes: entry.bytes,
                reason: "outside_desired_future",
            });
            continue;
        };

        if entry_satisfies_requirement(entry, entry.page, requirement) {
            retained_warm_entries.push(*entry);
        } else {
            stale_evict_candidates.push(GpuWarmupEvictCandidate {
                key: entry.key,
                page: entry.page,
                bytes: entry.bytes,
                reason: "requirement_mismatch",
            });
        }
    }

    let retained_warm_bytes = retained_warm_entries
        .iter()
        .fold(0usize, |acc, entry| acc.saturating_add(entry.bytes));
    let free_bytes = warm_capacity_bytes.saturating_sub(retained_warm_bytes);
    let mut upload_candidate = None;
    let mut replacement_evict_candidates = Vec::new();

    for candidate in ordered_candidates {
        if candidate_is_satisfied(candidate, &retained_warm_entries, history_entries) {
            continue;
        }
        if candidate.bytes > warm_capacity_bytes {
            continue;
        }

        if candidate.bytes <= free_bytes {
            upload_candidate = Some(GpuWarmupUploadCandidate {
                bgra_key: candidate.bgra_key,
                key: candidate.key,
                page: candidate.page,
                content_revision: candidate.content_revision,
                bytes: candidate.bytes,
                distance: candidate.distance,
                requirement: candidate.requirement,
            });
            break;
        }

        let needed = candidate.bytes.saturating_sub(free_bytes);
        let mut replaceable = retained_warm_entries
            .iter()
            .filter(|entry| {
                entry.page > candidate.page
                    || (entry.page == candidate.page
                        && !entry_satisfies_requirement(
                            entry,
                            candidate.page,
                            candidate.requirement,
                        ))
            })
            .copied()
            .collect::<Vec<_>>();
        replaceable.sort_unstable_by_key(|entry| {
            (
                std::cmp::Reverse(entry.page),
                std::cmp::Reverse(entry.bytes),
                std::cmp::Reverse(entry.key.render_signature.target_w),
                std::cmp::Reverse(entry.key.render_signature.target_h),
            )
        });
        let replaceable_bytes = replaceable
            .iter()
            .fold(0usize, |acc, entry| acc.saturating_add(entry.bytes));
        if replaceable_bytes < needed {
            break;
        }

        let mut freed = 0usize;
        for entry in replaceable {
            if freed >= needed {
                break;
            }
            freed = freed.saturating_add(entry.bytes);
            replacement_evict_candidates.push(GpuWarmupEvictCandidate {
                key: entry.key,
                page: entry.page,
                bytes: entry.bytes,
                reason: "rank_replacement",
            });
        }
        upload_candidate = Some(GpuWarmupUploadCandidate {
            bgra_key: candidate.bgra_key,
            key: candidate.key,
            page: candidate.page,
            content_revision: candidate.content_revision,
            bytes: candidate.bytes,
            distance: candidate.distance,
            requirement: candidate.requirement,
        });
        break;
    }

    GpuWarmupPlan {
        stale_evict_candidates,
        replacement_evict_candidates,
        upload_candidate,
    }
}

/// Rank a complete candidate set once for reuse by successive plans. Ranking
/// remains owned by the Planner and preserves its existing tie-break order.
pub(crate) fn order_gpu_warmup_candidates(
    candidates: &[GpuWarmupCandidateSnapshot],
) -> Vec<GpuWarmupCandidateSnapshot> {
    let mut ordered_candidates = candidates.to_vec();
    ordered_candidates.sort_unstable_by_key(|candidate| {
        (
            candidate.distance,
            candidate.page,
            candidate.key.render_signature.target_w,
            candidate.key.render_signature.target_h,
            candidate.bytes,
        )
    });
    ordered_candidates
}
