use super::*;

pub(super) const LIBRARY_DETAILS_ROW_HEIGHT: f32 = 38.0;
const LIBRARY_DETAILS_ICON_SIZE: f32 = 24.0;
const LIBRARY_DETAILS_THUMB_HEIGHT: f32 =
    LIBRARY_DETAILS_ROW_HEIGHT - LIBRARY_GRID_GAP - LIBRARY_GRID_ROW_SPACING;

pub(super) fn library_details_geometry(available_width: f32) -> LibraryGridGeometry {
    LibraryGridGeometry::new(
        available_width,
        1,
        LIBRARY_DETAILS_ICON_SIZE,
        LIBRARY_DETAILS_THUMB_HEIGHT,
    )
}

pub(super) fn library_grid_column_count(available_width: f32, thumb_width: f32) -> usize {
    ((available_width.max(0.0) + LIBRARY_GRID_GAP) / (thumb_width + LIBRARY_GRID_GAP))
        .floor()
        .max(1.0) as usize
}

pub(super) fn library_grid_row_height(thumb_height: f32) -> f32 {
    thumb_height + LIBRARY_GRID_GAP
}

pub(super) fn library_grid_row_pitch(thumb_height: f32) -> f32 {
    library_grid_row_height(thumb_height) + LIBRARY_GRID_ROW_SPACING
}

pub(super) fn library_grid_page_rows(viewport_height: f32, row_pitch: f32) -> usize {
    if !viewport_height.is_finite()
        || viewport_height <= 0.0
        || !row_pitch.is_finite()
        || row_pitch <= 0.0
    {
        return 1;
    }
    (viewport_height / row_pitch).floor().max(1.0) as usize
}

pub(super) fn library_prefetch_row_range(
    visible_rows: std::ops::Range<usize>,
    row_count: usize,
    page_rows: usize,
) -> std::ops::Range<usize> {
    let visible_start = visible_rows.start.min(row_count);
    let visible_end = visible_rows.end.min(row_count).max(visible_start);
    visible_start.saturating_sub(page_rows)..visible_end.saturating_add(page_rows).min(row_count)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LibraryGridLayout {
    pub(super) geometry: LibraryGridGeometry,
    pub(super) scrollbar_visible: bool,
}

impl LibraryGridLayout {
    pub(super) fn new(
        available_width: f32,
        display_thumb_width: f32,
        thumb_width: f32,
        thumb_height: f32,
        item_count: usize,
        viewport_height: Option<f32>,
    ) -> Self {
        let no_scrollbar_columns = library_grid_column_count(available_width, display_thumb_width);
        let no_scrollbar_geometry = LibraryGridGeometry::new(
            available_width,
            no_scrollbar_columns,
            thumb_width,
            thumb_height,
        );
        // Match egui ScrollArea's conditional rail: determine overflow from
        // the current content and measured viewport before laying out columns.
        // Never feed the previous VirtualList max_offset into this calculation.
        let scrollbar_visible = viewport_height
            .is_some_and(|height| no_scrollbar_geometry.content_height(item_count) > height);
        let scrollbar_width = if scrollbar_visible {
            LIBRARY_GRID_SCROLLBAR_WIDTH
        } else {
            0.0
        };
        let available_width = (available_width - scrollbar_width).max(0.0);
        let columns = library_grid_column_count(available_width, display_thumb_width);
        let geometry =
            LibraryGridGeometry::new(available_width, columns, thumb_width, thumb_height);
        Self {
            geometry,
            scrollbar_visible,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LibraryGridGeometry {
    pub(super) columns: usize,
    pub(super) thumb_width: f32,
    pub(super) thumb_height: f32,
    pub(super) side_margin: f32,
    pub(super) horizontal_gap: f32,
    pub(super) row_height: f32,
    pub(super) row_pitch: f32,
}

impl LibraryGridGeometry {
    pub(super) fn new(
        available_width: f32,
        columns: usize,
        thumb_width: f32,
        thumb_height: f32,
    ) -> Self {
        let columns = columns.max(1);
        let thumb_width = if thumb_width.is_finite() {
            thumb_width.max(1.0)
        } else {
            1.0
        };
        let thumb_height = if thumb_height.is_finite() {
            thumb_height.max(1.0)
        } else {
            1.0
        };
        let available_width = if available_width.is_finite() {
            available_width.max(0.0)
        } else {
            0.0
        };
        let base_width =
            thumb_width * columns as f32 + LIBRARY_GRID_GAP * columns.saturating_sub(1) as f32;
        let side_margin = (available_width - base_width).max(0.0) / (columns as f32 + 1.0);
        let row_height = library_grid_row_height(thumb_height);
        Self {
            columns,
            thumb_width,
            thumb_height,
            side_margin,
            horizontal_gap: LIBRARY_GRID_GAP + side_margin,
            row_height,
            row_pitch: row_height + LIBRARY_GRID_ROW_SPACING,
        }
    }

    pub(super) fn row_count(self, item_count: usize) -> usize {
        item_count.div_ceil(self.columns)
    }

    pub(super) fn content_height(self, item_count: usize) -> f32 {
        let rows = self.row_count(item_count);
        if rows == 0 {
            0.0
        } else {
            self.row_height * rows as f32 + LIBRARY_GRID_ROW_SPACING * rows.saturating_sub(1) as f32
        }
    }

    pub(super) fn visible_rows(
        self,
        scroll_offset_y: f32,
        viewport_height: f32,
        item_count: usize,
    ) -> Option<std::ops::Range<usize>> {
        if self.row_count(item_count) == 0
            || !viewport_height.is_finite()
            || viewport_height <= 0.0
            || !self.row_pitch.is_finite()
            || self.row_pitch <= 0.0
        {
            return None;
        }
        let scroll_y = (-scroll_offset_y).max(0.0);
        let first_row = (scroll_y / self.row_pitch).floor() as usize;
        let end_row = ((scroll_y + viewport_height) / self.row_pitch)
            .ceil()
            .max(first_row.saturating_add(1) as f32) as usize;
        Some(first_row..end_row)
    }

    pub(super) fn item_range_for_rows(
        self,
        rows: std::ops::Range<usize>,
        item_count: usize,
    ) -> std::ops::Range<usize> {
        let row_count = self.row_count(item_count);
        let first_row = rows.start.min(row_count);
        let row_end = rows.end.min(row_count).max(first_row);
        let first = first_row.saturating_mul(self.columns);
        let last = row_end.saturating_mul(self.columns).min(item_count);
        first..last
    }

    pub(super) fn row_element_height(self, row: usize, row_count: usize) -> f32 {
        self.row_height
            + if row.saturating_add(1) < row_count {
                LIBRARY_GRID_ROW_SPACING
            } else {
                0.0
            }
    }

    pub(super) fn cell_screen_origin(
        self,
        index: usize,
        viewport_left: f32,
        viewport_top: f32,
        scroll_x: f32,
        scroll_y: f32,
    ) -> (f32, f32) {
        let row = index / self.columns;
        let column = index % self.columns;
        (
            viewport_left
                + scroll_x
                + self.side_margin
                + column as f32 * (self.thumb_width + self.horizontal_gap),
            viewport_top + scroll_y + row as f32 * self.row_pitch,
        )
    }

    pub(super) fn index_at_content_point(self, x: f32, y: f32, item_count: usize) -> Option<usize> {
        let column_pitch = self.thumb_width + self.horizontal_gap;
        if item_count == 0
            || !x.is_finite()
            || !y.is_finite()
            || self.row_pitch <= 0.0
            || column_pitch <= 0.0
            || x < self.side_margin
            || y < 0.0
        {
            return None;
        }

        let row = (y / self.row_pitch).floor() as usize;
        let first = row.saturating_mul(self.columns);
        if first >= item_count {
            return None;
        }
        let row_y = y - row as f32 * self.row_pitch;
        if !(0.0..self.thumb_height).contains(&row_y) {
            return None;
        }

        let relative_x = x - self.side_margin;
        let column = (relative_x / column_pitch).floor() as usize;
        if column >= self.columns {
            return None;
        }
        let cell_x = relative_x - column as f32 * column_pitch;
        if !(0.0..self.thumb_width).contains(&cell_x) {
            return None;
        }

        let index = first.saturating_add(column);
        (index < item_count).then_some(index)
    }
}

pub(super) fn library_grid_selection_target(
    columns: usize,
    thumb_height: f32,
    viewport_height: f32,
    direction: GridSelectionDirection,
    current: Option<usize>,
    item_count: usize,
) -> Option<usize> {
    if item_count == 0 {
        return None;
    }
    let last = item_count - 1;
    let columns = columns.max(1);
    let current_index = current.unwrap_or(0).min(last);
    let row_start = current_index / columns * columns;
    let row_end = row_start
        .saturating_add(columns.saturating_sub(1))
        .min(last);
    let current_column = current_index % columns;
    let final_row_start = last / columns * columns;
    Some(match direction {
        GridSelectionDirection::Up => current.map_or(0, |index| index.saturating_sub(columns)),
        GridSelectionDirection::Down => current.map_or(columns.min(last), |index| {
            index.saturating_add(columns).min(last)
        }),
        GridSelectionDirection::Left => current.map_or(0, |index| index.saturating_sub(1)),
        GridSelectionDirection::Right => {
            current.map_or(1.min(last), |index| index.saturating_add(1).min(last))
        }
        GridSelectionDirection::RowStart => row_start,
        GridSelectionDirection::RowEnd => row_end,
        GridSelectionDirection::ColumnStart => current_column,
        GridSelectionDirection::ColumnEnd => {
            final_row_start.saturating_add(current_column).min(last)
        }
        GridSelectionDirection::ListStart => 0,
        GridSelectionDirection::ListEnd => last,
        GridSelectionDirection::PageUp | GridSelectionDirection::PageDown => {
            let row_pitch = library_grid_row_pitch(thumb_height);
            let visible_rows = library_grid_page_rows(viewport_height, row_pitch);
            let step = columns.saturating_mul(visible_rows).max(1);
            match direction {
                GridSelectionDirection::PageUp => current_index.saturating_sub(step),
                GridSelectionDirection::PageDown => current_index.saturating_add(step).min(last),
                _ => unreachable!(),
            }
        }
    })
}

pub(super) fn library_grid_reveal_index(
    scroll: &VirtualListScrollHandle,
    visible_at: usize,
    columns: usize,
    thumb_height: f32,
) -> bool {
    let row_height = library_grid_row_height(thumb_height);
    let row_top = (visible_at / columns.max(1)) as f32 * library_grid_row_pitch(thumb_height);
    let row_bottom = row_top + row_height;
    let viewport_height = (scroll.bounds().size.height / px(1.)).max(row_height);
    let current_top = (-(scroll.offset().y / px(1.))).max(0.0);
    let next_top = if row_top < current_top {
        row_top
    } else if row_bottom > current_top + viewport_height {
        row_bottom - viewport_height
    } else {
        current_top
    };
    let scroll_changed = (next_top - current_top).abs() > 0.5;
    if scroll_changed {
        scroll.set_offset(point(px(0.), px(-next_top.max(0.))));
    }
    scroll_changed
}

pub(super) fn library_details_reveal_index(
    scroll: &VirtualListScrollHandle,
    visible_at: usize,
) -> bool {
    let row_top = visible_at as f32 * LIBRARY_DETAILS_ROW_HEIGHT;
    let row_bottom = row_top + LIBRARY_DETAILS_ROW_HEIGHT - LIBRARY_GRID_ROW_SPACING;
    let viewport_height = (scroll.bounds().size.height / px(1.))
        .max(LIBRARY_DETAILS_ROW_HEIGHT - LIBRARY_GRID_ROW_SPACING);
    let current_top = (-(scroll.offset().y / px(1.))).max(0.0);
    let next_top = if row_top < current_top {
        row_top
    } else if row_bottom > current_top + viewport_height {
        row_bottom - viewport_height
    } else {
        current_top
    };
    let scroll_changed = (next_top - current_top).abs() > 0.5;
    if scroll_changed {
        scroll.set_offset(point(px(0.), px(-next_top.max(0.))));
    }
    scroll_changed
}

pub(super) fn library_grid_row_shell(
    row: usize,
    geometry: LibraryGridGeometry,
    row_count: usize,
) -> Div {
    div()
        .w_full()
        .h(px(geometry.row_element_height(row, row_count)))
        .flex()
        .justify_start()
        .gap(px(geometry.horizontal_gap))
        .px(px(geometry.side_margin))
}

pub(super) type VideoThumbnailRequest = (u64, Option<SystemTime>, u64);
