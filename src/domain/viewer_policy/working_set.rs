use std::collections::HashSet;

use crate::domain::{app_settings::ViewerQuality, archive::BookId, archive_settings::SpreadMode};

const RENDER_SIGNATURE_SUITABILITY_NUMERATOR: u32 = 105;
const RENDER_SIGNATURE_SUITABILITY_DENOMINATOR: u32 = 100;

/// BG / interactive がどの decode 条件で生成されたかを表す署名。
/// 表示成立条件は別型に分離する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RenderSignature {
    pub(crate) quality: ViewerQuality,
    /// decode request の基準幅。生成実寸とは限らない。
    pub(crate) target_w: u32,
    /// decode request の基準高さ。生成実寸とは限らない。
    pub(crate) target_h: u32,
    /// GPU 上限は decode 条件として保持する。
    pub(crate) max_tex_side: u32,
    pub(crate) full_equivalent_w: u32,
}

impl RenderSignature {
    pub(crate) fn from_decode_request(
        quality: ViewerQuality,
        target_w: u32,
        target_h: u32,
        max_tex_side: u32,
        full_equivalent_w: u32,
    ) -> Self {
        Self {
            quality,
            target_w,
            target_h,
            max_tex_side,
            full_equivalent_w: if quality == ViewerQuality::Speed {
                full_equivalent_w
            } else {
                0
            },
        }
    }

    pub(crate) fn is_suitable_for(self, requirement: DisplayRequirement) -> bool {
        self.quality == requirement.quality
            && (self.quality != ViewerQuality::Speed
                || self.full_equivalent_w == requirement.full_equivalent_w)
            && self.max_tex_side == requirement.max_tex_side
            && self
                .target_w
                .saturating_mul(RENDER_SIGNATURE_SUITABILITY_NUMERATOR)
                >= requirement
                    .required_w
                    .saturating_mul(RENDER_SIGNATURE_SUITABILITY_DENOMINATOR)
            && self
                .target_h
                .saturating_mul(RENDER_SIGNATURE_SUITABILITY_NUMERATOR)
                >= requirement
                    .required_h
                    .saturating_mul(RENDER_SIGNATURE_SUITABILITY_DENOMINATOR)
    }

    pub(crate) fn mismatch_reason(self, requirement: DisplayRequirement) -> Option<&'static str> {
        if self.quality != requirement.quality {
            return Some("quality mismatch");
        }
        if self.quality == ViewerQuality::Speed
            && self.full_equivalent_w != requirement.full_equivalent_w
        {
            return Some("full equivalent mismatch");
        }
        if self.max_tex_side != requirement.max_tex_side {
            return Some("max_tex_side mismatch");
        }
        if self
            .target_w
            .saturating_mul(RENDER_SIGNATURE_SUITABILITY_NUMERATOR)
            < requirement
                .required_w
                .saturating_mul(RENDER_SIGNATURE_SUITABILITY_DENOMINATOR)
            || self
                .target_h
                .saturating_mul(RENDER_SIGNATURE_SUITABILITY_NUMERATOR)
                < requirement
                    .required_h
                    .saturating_mul(RENDER_SIGNATURE_SUITABILITY_DENOMINATOR)
        {
            return Some("insufficient resolution");
        }
        None
    }
}

/// 保存 key の完全一致ではなく、`RenderSignature::is_suitable_for()` の 5% tolerance を使って
/// History / Warm / Planner の同一 page 内候補を決める。
pub(crate) fn page_render_signature_rank(
    candidate_page: u32,
    candidate_signature: RenderSignature,
    required_page: u32,
    requirement: DisplayRequirement,
    bytes: usize,
) -> Option<(u64, u32, u32, usize)> {
    if candidate_page != required_page {
        return None;
    }
    if !candidate_signature.is_suitable_for(requirement) {
        return None;
    }
    let score = candidate_signature
        .target_w
        .abs_diff(requirement.required_w) as u64
        + candidate_signature
            .target_h
            .abs_diff(requirement.required_h) as u64;
    Some((
        score,
        candidate_signature.target_w,
        candidate_signature.target_h,
        bytes,
    ))
}

/// 表示成立に必要な最低条件。`RenderSignature` の要求寸法と比較する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DisplayRequirement {
    pub(crate) quality: ViewerQuality,
    /// 表示成立に必要な最小幅。
    pub(crate) required_w: u32,
    /// 表示成立に必要な最小高さ。
    pub(crate) required_h: u32,
    /// 表示条件に使う GPU 上限。
    pub(crate) max_tex_side: u32,
    pub(crate) full_equivalent_w: u32,
}

impl DisplayRequirement {
    pub(crate) fn from_display_request(
        quality: ViewerQuality,
        required_w: u32,
        required_h: u32,
        max_tex_side: u32,
        full_equivalent_w: u32,
    ) -> Self {
        Self {
            quality,
            required_w,
            required_h,
            max_tex_side,
            full_equivalent_w: if quality == ViewerQuality::Speed {
                full_equivalent_w
            } else {
                0
            },
        }
    }
}

/// Working-set のナビゲーション起点。
/// フィールド値は物理 page index で持ち、spread / unit index は使わない。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WorkingSetAnchorPage {
    /// ナビゲーションで直接選ばれた物理 page。
    Single { requested_page: u32 },
    /// forced-spread のナビゲーション基準物理 page。
    Spread { navigation_page: u32 },
    /// AUTO のナビゲーション基準物理 page。
    Auto { navigation_page: u32 },
}

impl WorkingSetAnchorPage {
    /// この anchor が表す物理 page index を返す。
    pub(crate) fn navigation_page(self) -> u32 {
        match self {
            Self::Single { requested_page } => requested_page,
            Self::Spread { navigation_page } => navigation_page,
            Self::Auto { navigation_page } => navigation_page,
        }
    }
}

/// 進行方向を厚く、逆方向を少し残すための評価方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Direction {
    Forward,
    Backward,
}

impl Direction {
    pub(crate) fn from_nav_delta(delta: i32) -> Option<Self> {
        match delta.cmp(&0) {
            std::cmp::Ordering::Greater => Some(Self::Forward),
            std::cmp::Ordering::Less => Some(Self::Backward),
            std::cmp::Ordering::Equal => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Backward => "backward",
        }
    }

    pub(crate) fn signed_offset(self, step_index: usize) -> i64 {
        match self {
            Self::Forward => match step_index {
                0 => 1,
                n if n % 2 == 1 => (n as i64 / 2) + 2,
                n => -(n as i64 / 2),
            },
            Self::Backward => match step_index {
                0 => -1,
                n if n % 2 == 1 => -((n as i64 / 2) + 2),
                n => n as i64 / 2,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PageRenderSignatureKey {
    pub(crate) page: u32,
    pub(crate) render_signature: RenderSignature,
}

/// GPU 層の共通メタ情報。History / Warmup / Planner が同じ構造を参照する。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GpuTextureEntrySnapshot {
    pub(crate) key: PageRenderSignatureKey,
    pub(crate) page: u32,
    pub(crate) bytes: usize,
}

/// 巨大 page を BG へ再投入し続けるループを防ぐための負キャッシュ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BgAdmissionState {
    Admissible,
    TooLargeForBgBgra,
    InsertDidNotSurvive,
}

/// BG 結果を受理するための明示的な render 条件。
#[derive(Clone, Debug)]
pub(crate) struct BgRenderContext {
    pub(crate) book_id: BookId,
    pub(crate) quality: ViewerQuality,
    pub(crate) spread_setting: SpreadMode,
    pub(crate) spread_mode: bool,
    pub(crate) cover_blank: bool,
    pub(crate) full_equivalent_area_w: u32,
    pub(crate) full_equivalent_area_h: u32,
    pub(crate) max_tex_side: u32,
}

/// Working Set は論理的に欲しい page 集合であり、実際にBGRA8で保持できたpage集合ではない。
/// page 単位で束ね、BG 先読みの投入順と採否を分離する。
#[derive(Clone, Copy, Debug)]
pub(crate) struct WorkingSetPage {
    pub(crate) page: u32,
}

/// page 単位の Working Set を保持し、BG FIFO と eviction の基準を共通化する。
/// Worker 数や FIFO 容量はここでは扱わない。
#[derive(Clone, Debug)]
pub(crate) struct WorkingSetPlan {
    pages: Vec<WorkingSetPage>,
}

impl WorkingSetPlan {
    pub(crate) fn new(_anchor_page: WorkingSetAnchorPage, _direction: Direction) -> Self {
        Self { pages: Vec::new() }
    }

    pub(crate) fn push(&mut self, page: WorkingSetPage) {
        self.pages.push(page);
    }

    pub(crate) fn pages(&self) -> &[WorkingSetPage] {
        &self.pages
    }

    pub(crate) fn page_count(&self) -> usize {
        self.pages.len()
    }
}

pub(crate) fn spread_mode_tag(mode: SpreadMode) -> u8 {
    match mode {
        SpreadMode::Auto => 0,
        SpreadMode::Single => 1,
        SpreadMode::Spread => 2,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct InteractiveRequestCacheKey {
    pub(crate) entry_id: BookId,
    pub(crate) page_count: u32,
    pub(crate) spread_mode: u8,
    pub(crate) quality: ViewerQuality,
    pub(crate) display_w: u32,
    pub(crate) display_h: u32,
    pub(crate) max_tex_side: u32,
    pub(crate) working_set_anchor_page: u32,
    pub(crate) direction: Direction,
}

#[derive(Clone, Debug)]
pub(crate) struct InteractiveRequestPlanCache {
    pub(crate) key: InteractiveRequestCacheKey,
    pub(crate) plan: WorkingSetPlan,
}

/// Public ViewerState の interactive page 候補選定。
pub(crate) fn interactive_request_plan(
    anchor_page: WorkingSetAnchorPage,
    direction: Direction,
    page_count: u32,
    candidate_limit: usize,
) -> (WorkingSetPlan, usize) {
    let mut plan = WorkingSetPlan::new(anchor_page, direction);
    let mut candidate_scan_count = 0usize;
    let mut seen_pages = HashSet::new();
    let mut push_candidate = |candidate_page: u32| {
        candidate_scan_count = candidate_scan_count.saturating_add(1);
        if !seen_pages.insert(candidate_page) {
            return;
        }
        plan.push(WorkingSetPage {
            page: candidate_page,
        });
    };

    push_candidate(anchor_page.navigation_page());
    for step_index in 0..candidate_limit {
        let offset = direction.signed_offset(step_index);
        let candidate_page_i64 = i64::from(anchor_page.navigation_page()) + offset;
        if candidate_page_i64 < 0 || candidate_page_i64 >= i64::from(page_count) {
            continue;
        }
        push_candidate(candidate_page_i64 as u32);
    }

    (plan, candidate_scan_count)
}

/// BG decode の結果を render_signature 単位で追跡し、古い結果の混入を防ぐ。
#[derive(Clone, Debug)]
pub(crate) struct BgInflightEntry {
    pub(crate) page: u32,
    pub(crate) render_signature: RenderSignature,
    pub(crate) render_context: BgRenderContext,
}

impl BgInflightEntry {
    pub(crate) fn key(&self) -> PageRenderSignatureKey {
        PageRenderSignatureKey {
            page: self.page,
            render_signature: self.render_signature,
        }
    }
}
