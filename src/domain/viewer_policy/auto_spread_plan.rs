use std::convert::TryFrom;

use crate::domain::page_map::BookPageMap;

/// AUTO ルールで縦長判定する。
fn is_portrait_page(orig_w: u32, orig_h: u32) -> Option<bool> {
    (orig_w > 0).then_some(orig_h as f32 / orig_w as f32 >= 1.1)
}

/// 論理ページのメタ情報から作る不変の AUTO 表示単位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AutoDisplayUnit {
    first_page: u32,
    second_page: Option<u32>,
}

impl AutoDisplayUnit {
    fn new(first_page: u32, second_page: Option<u32>) -> Self {
        Self {
            first_page,
            second_page,
        }
    }

    /// この表示単位の論理アンカー page を返す。
    pub(crate) fn anchor_page(&self) -> u32 {
        self.first_page
    }

    /// この表示単位に含まれる論理 page を返す。
    pub(crate) fn pages(&self) -> (u32, Option<u32>) {
        (self.first_page, self.second_page)
    }
}

/// 論理 page で引ける不変の AUTO 表示計画。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AutoSpreadPlan {
    units: Vec<AutoDisplayUnit>,
    page_to_unit: Vec<usize>,
}

impl AutoSpreadPlan {
    /// `logical_page` を含む表示単位を返す。
    pub(crate) fn unit_for_logical_page(&self, logical_page: u32) -> Option<&AutoDisplayUnit> {
        self.unit_index_for_logical_page(logical_page)
            .and_then(|unit_index| self.units.get(unit_index))
    }

    /// `logical_page` を含む単位の論理アンカー page を返す。
    pub(crate) fn anchor_for_logical_page(&self, logical_page: u32) -> Option<u32> {
        self.unit_for_logical_page(logical_page)
            .map(AutoDisplayUnit::anchor_page)
    }

    /// `unit_index` の論理 page を返す。
    ///
    /// `unit_index` は内部の 0-based 計画 index であり、論理 page ではない。
    pub(crate) fn pages_for_unit_index(&self, unit_index: usize) -> Option<(u32, Option<u32>)> {
        self.units.get(unit_index).map(AutoDisplayUnit::pages)
    }

    /// `logical_page` を含む単位の論理 page を返す。
    pub(crate) fn pages_for_logical_page(&self, logical_page: u32) -> Option<(u32, Option<u32>)> {
        self.unit_index_for_logical_page(logical_page)
            .and_then(|unit_index| self.pages_for_unit_index(unit_index))
    }

    /// `logical_page_or_anchor` の次単位の論理アンカー page を返す。
    pub(crate) fn next_anchor(&self, logical_page_or_anchor: u32) -> Option<u32> {
        let unit_index = self.unit_index_for_logical_page(logical_page_or_anchor)?;
        self.units
            .get(unit_index.checked_add(1)?)
            .map(AutoDisplayUnit::anchor_page)
    }

    /// `logical_page_or_anchor` の前単位の論理アンカー page を返す。
    pub(crate) fn previous_anchor(&self, logical_page_or_anchor: u32) -> Option<u32> {
        let unit_index = self.unit_index_for_logical_page(logical_page_or_anchor)?;
        self.units
            .get(unit_index.checked_sub(1)?)
            .map(AutoDisplayUnit::anchor_page)
    }

    fn unit_index_for_logical_page(&self, logical_page: u32) -> Option<usize> {
        let page_index = usize::try_from(logical_page).ok()?;
        let unit_index = *self.page_to_unit.get(page_index)?;
        self.units.get(unit_index)?;
        Some(unit_index)
    }
}

/// Public ViewerState の Auto 不可時の設定正規化。
pub(crate) fn normalize_spread_setting(
    spread_setting: crate::domain::archive_settings::SpreadMode,
    auto_mode_available: bool,
) -> crate::domain::archive_settings::SpreadMode {
    use crate::domain::archive_settings::SpreadMode;

    match (spread_setting, auto_mode_available) {
        (SpreadMode::Auto, true) => SpreadMode::Auto,
        (SpreadMode::Auto, false) => SpreadMode::Single,
        (other, _) => other,
    }
}

/// Public ViewerState の Spread ボタンと同じ設定遷移。
pub(crate) fn next_spread_setting(
    spread_setting: &crate::domain::archive_settings::SpreadMode,
    auto_mode_available: bool,
) -> crate::domain::archive_settings::SpreadMode {
    use crate::domain::archive_settings::SpreadMode;

    match (spread_setting, auto_mode_available) {
        (SpreadMode::Auto, true) | (SpreadMode::Auto, false) => SpreadMode::Single,
        (SpreadMode::Single, true) | (SpreadMode::Single, false) => SpreadMode::Spread,
        (SpreadMode::Spread, true) => SpreadMode::Auto,
        (SpreadMode::Spread, false) => SpreadMode::Single,
    }
}

/// 論理 page のメタ情報から不変の AUTO 表示計画を作る。
pub(crate) fn build_auto_spread_plan(
    page_map: &BookPageMap,
    cover_blank: bool,
) -> Option<AutoSpreadPlan> {
    let page_count = page_map.page_count();
    let mut units = Vec::with_capacity(page_count);
    let mut page_to_unit = Vec::with_capacity(page_count);

    if page_count == 0 {
        return Some(AutoSpreadPlan {
            units,
            page_to_unit,
        });
    }

    let mut page = 0usize;
    while page < page_count {
        let current = page_map.get(page)?;
        let current_is_portrait = is_portrait_page(current.width, current.height)?;
        let unit_index = units.len();
        let first_page = u32::try_from(page).ok()?;

        if cover_blank && page == 0 {
            units.push(AutoDisplayUnit::new(first_page, None));
            page_to_unit.push(unit_index);
            page = page.saturating_add(1);
            continue;
        }

        let next = page.checked_add(1);
        let can_spread = next.and_then(|next_page| {
            let next = page_map.get(next_page)?;
            let next_is_portrait = is_portrait_page(next.width, next.height)?;
            Some(current_is_portrait && next_is_portrait)
        }) == Some(true);

        if can_spread {
            let second_page = u32::try_from(page + 1).ok()?;
            units.push(AutoDisplayUnit::new(first_page, Some(second_page)));
            page_to_unit.push(unit_index);
            page_to_unit.push(unit_index);
            page = page.saturating_add(2);
        } else {
            units.push(AutoDisplayUnit::new(first_page, None));
            page_to_unit.push(unit_index);
            page = page.saturating_add(1);
        }
    }

    Some(AutoSpreadPlan {
        units,
        page_to_unit,
    })
}

pub(crate) fn display_pages_for_physical_page(
    physical_page: u32,
    page_count: u32,
    spread_setting: &crate::domain::archive_settings::SpreadMode,
    cover_blank: bool,
    auto_plan: Option<&AutoSpreadPlan>,
) -> (Option<u32>, Option<u32>) {
    if page_count > 0 && physical_page >= page_count {
        return (None, None);
    }
    let leading_cover_blank_spread = cover_blank
        && physical_page == 0
        && !matches!(
            spread_setting,
            crate::domain::archive_settings::SpreadMode::Single
        )
        && page_count > 0;
    if leading_cover_blank_spread {
        return (Some(0), None);
    }
    match spread_setting {
        crate::domain::archive_settings::SpreadMode::Auto => auto_plan
            .and_then(|plan| plan.pages_for_logical_page(physical_page))
            .map(|(first, second)| (Some(first), second))
            .unwrap_or((Some(physical_page), None)),
        crate::domain::archive_settings::SpreadMode::Spread => {
            if cover_blank && physical_page == 0 {
                (Some(0), None)
            } else if page_count == 0 {
                (Some(physical_page), physical_page.checked_add(1))
            } else if physical_page + 1 < page_count {
                (Some(physical_page), Some(physical_page + 1))
            } else {
                (Some(physical_page), None)
            }
        }
        crate::domain::archive_settings::SpreadMode::Single => (Some(physical_page), None),
    }
}

pub(crate) fn navigation_target_page(
    physical_page: u32,
    page_count: u32,
    forward: bool,
    spread_setting: &crate::domain::archive_settings::SpreadMode,
    cover_blank: bool,
    auto_plan: Option<&AutoSpreadPlan>,
) -> Option<u32> {
    if matches!(
        spread_setting,
        crate::domain::archive_settings::SpreadMode::Auto
    ) && auto_plan.is_some()
    {
        return if forward {
            auto_plan.and_then(|plan| plan.next_anchor(physical_page))
        } else {
            auto_plan.and_then(|plan| plan.previous_anchor(physical_page))
        };
    }
    let (_visible_left, visible_right) = display_pages_for_physical_page(
        physical_page,
        page_count,
        spread_setting,
        cover_blank,
        auto_plan,
    );
    let step = if visible_right.is_some() { 2 } else { 1 };
    if forward {
        let next_page = physical_page.saturating_add(step);
        (next_page < page_count).then_some(next_page)
    } else {
        let prev_page = physical_page.saturating_sub(step);
        (prev_page != physical_page).then_some(prev_page)
    }
}

/// Public ViewerState が現在の要求に設定する実効 Spread 状態。
pub(crate) fn effective_spread_for_page(
    physical_page: u32,
    page_count: u32,
    spread_setting: &crate::domain::archive_settings::SpreadMode,
    cover_blank: bool,
    auto_plan: Option<&AutoSpreadPlan>,
) -> bool {
    let (_, right) = display_pages_for_physical_page(
        physical_page,
        page_count,
        spread_setting,
        cover_blank,
        auto_plan,
    );
    let leading_cover_blank = cover_blank
        && physical_page == 0
        && page_count > 0
        && !matches!(
            spread_setting,
            crate::domain::archive_settings::SpreadMode::Single
        );
    right.is_some() || leading_cover_blank
}
